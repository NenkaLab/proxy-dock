//! The window: our own 48px title bar (Windows keeps snap layouts through the caption hit test), then the
//! navigation and the current page, laid out by the window's size class.

use gpui::{
    AnimationExt as _, AnimationPhase, AnyView, App, AppContext, Context, Entity, FocusHandle, Focusable as _,
    IntoElement, ParentElement, Render, Role, SharedString, SpringAnimation, Styled, Window, div, img, prelude::*, px,
};

use routedock_core::i18n::tr;

use crate::{
    form::sheet::{EditorSheet, SheetClosed},
    layout::{NavKind, SizeClass},
    lock::gate::{LockGate, Refused},
    pages::{
        MAX_CONTENT,
        canvas::CanvasPage,
        conns::ConnsPage,
        home::HomePage,
        logs::LogsPage,
        network::NetworkPage,
        profiles::ProfilesView,
        routines::RoutinesPage,
        setfile::FileView,
        settings::SettingsPage,
        speed::SpeedPage,
        stats::StatsPage,
        welcome::{Start, Welcome},
        wizard::{WizardEvent, WizardView},
    },
    theme::{Theme, look, motion, typescale},
    ui::{self, StyledExt, nav::NavItem, nav::Navigation, title},
    win::WindowLook,
};

pub struct AppView {
    page: usize,
    home: Entity<HomePage>,
    stats: Entity<StatsPage>,
    conns: Entity<ConnsPage>,
    profiles: Entity<ProfilesView>,
    routines: Entity<RoutinesPage>,
    canvas: Entity<CanvasPage>,
    speed: Entity<SpeedPage>,
    /// the two network tests (the speed test is one)
    network: Entity<NetworkPage>,
    logs: Entity<LogsPage>,
    settings: Entity<SettingsPage>,
    focus: FocusHandle,
    /// the message at the bottom (a new `seq` each), and when it goes
    /// (its number, text, error, shown: false while it leaves)
    snack: Option<(u64, SharedString, bool, bool)>,
    /// the message that comes when that one is gone: its text, whether it is an error, its seconds
    next_snack: Option<(SharedString, bool, f32)>,
    /// the editor and the QR dialog are leaving (drawn going away for `motion::EXIT`, then dropped)
    editor_closing: bool,
    qr_closing: bool,
    snack_seq: u64,
    /// the way to the core (the window was started by RouteDock)
    core: Option<crate::panel::link::Sender>,
    /// the block editor, while one is open
    editor: Option<(Entity<EditorSheet>, gpui::Subscription)>,
    /// what came from the core for the editor, applied when drawing (making the sheet needs the window)
    editor_in: Vec<EditorIn>,
    /// another page, or something on the canvas, was asked for with unsaved changes in the editor: the question
    /// about them
    leaving: Option<Leaving>,
    /// where to go once the editor's changes are saved
    after_save: Option<Goal>,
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
    /// "Quit with the X button"
    close_exits: bool,
    /// the first-run guide
    welcome: Entity<Welcome>,
    wizard: Entity<WizardView>,
    /// a settings file saved or opened
    file: Entity<FileView>,
    /// a narrow window's navigation is over the page: shown, or on its way out; and where the keyboard was before it
    nav: Option<bool>,
    nav_from: Option<FocusHandle>,
    /// it has been given the keyboard
    nav_in: bool,
    nav_focus: FocusHandle,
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
            this.snack(routedock_core::i18n::tr("Copied"), false, 4.0, cx)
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
            window.focus(&this.focus, cx);
            match start {
                // (answered once one is made)
                Start::Steps => this.wizard.update(cx, |w, cx| w.open(window, cx)),
                Start::Look | Start::Skip => {
                    this.canvas.update(cx, |p, _| p.welcomed());
                    this.page = CANVAS_PAGE;
                }
            }
            cx.notify();
        })
        .detach();
        let wizard = cx.new(|_| WizardView::new(core.clone()));
        cx.observe(&wizard, |_, _, cx| cx.notify()).detach();
        let file = cx.new(|_| FileView::new(core.clone()));
        cx.observe(&file, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&wizard, window, |this, _, e: &WizardEvent, window, cx| {
            match e {
                WizardEvent::Made => this.canvas.update(cx, |p, _| p.show_new()),
                WizardEvent::Say(text) => this.snack(text.clone(), false, 4.0, cx),
                WizardEvent::Show(id) => {
                    this.page = CANVAS_PAGE;
                    window.focus(&this.focus, cx);
                    this.canvas.update(cx, |p, cx| {
                        p.go_to(id);
                        cx.notify();
                    });
                }
            }
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&canvas, window, |this, _, _: &crate::pages::canvas::NewProxy, window, cx| {
            this.wizard.update(cx, |w, cx| w.open(window, cx));
        })
        .detach();
        cx.subscribe_in(&canvas, window, |this, _, _: &crate::pages::canvas::Waits, window, cx| {
            this.leave_for(Goal::Canvas, window, cx);
        })
        .detach();
        let home = cx.new(|_| HomePage::new(core.clone(), profiles.clone()));
        cx.subscribe_in(&home, window, |this, _, e: &crate::pages::home::Open, window, cx| {
            let to = match e {
                crate::pages::home::Open::NewProxy => return this.wizard.update(cx, |w, cx| w.open(window, cx)),
                crate::pages::home::Open::Stats => STATS_PAGE,
                crate::pages::home::Open::Conns => CONNS_PAGE,
                crate::pages::home::Open::Routines => ROUTINES_PAGE,
                crate::pages::home::Open::Vms => {
                    this.settings.update(cx, |p, cx| p.show(crate::work::settings::Tab::Bypass, cx));
                    SETTINGS_PAGE
                }
            };
            this.turn_to(to, window, cx);
        })
        .detach();
        let awaiting_core = core.is_some();
        Self {
            // (ROUTEDOCK_PROTO_PAGE=n: at that page, for a picture of it); ROUTEDOCK_PAGE is the tray's
            page: crate::debug_env("ROUTEDOCK_PROTO_PAGE")
                .and_then(|n| n.parse().ok())
                .or_else(|| Some(page_of(std::env::var("ROUTEDOCK_PAGE").ok()?.parse().ok()?)))
                .unwrap_or(0),
            home,
            profiles,
            routines,
            network,
            logs,
            stats,
            conns: cx.new(|cx| ConnsPage::new(core.clone(), cx)),
            canvas,
            speed,
            settings,
            focus,
            snack: None,
            next_snack: None,
            editor_closing: false,
            qr_closing: false,
            snack_seq: 0,
            core,
            editor: None,
            editor_in: Vec::new(),
            leaving: None,
            after_save: None,
            qr: None,
            dialog_focus: cx.focus_handle(),
            focus_before: None,
            lock,
            opacity: None,
            opacity_from: None,
            opacity_focus: cx.focus_handle(),
            awaiting_core,
            close_exits: false,
            welcome,
            wizard,
            file,
            nav: None,
            nav_from: None,
            nav_in: false,
            nav_focus: cx.focus_handle(),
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
        if let Some(on) = v["values"]["close_exits"].as_bool() {
            self.close_exits = on;
        }
        if let Some(on) = v["values"]["flow_fins"].as_bool() {
            self.canvas.update(cx, |p, cx| {
                p.set_fins(on);
                cx.notify();
            });
        }
    }

    /// The user closes the window (the core closing it, or Ctrl+Q, is not that): its place is kept, and the whole app
    /// goes too if the settings say so.
    pub fn closing(&self, cx: &mut gpui::App) {
        WindowLook::moved(true, cx);
        if let Some(core) = self.core.as_ref().filter(|_| self.close_exits) {
            core.send(&serde_json::json!({"cmd": "quit"}));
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
            self.file.update(cx, |f, _| f.put_away());
            self.qr = None;
            self.focus_before = None;
            self.leaving = None;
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
            // (a change on the board is told to an open editor of that block only)
            if let EditorIn::Form(form) = &news
                && form.board.is_some()
                && (self.editor_closing || self.editor.as_ref().is_none_or(|(e, _)| e.read(cx).block() != form.id))
            {
                continue;
            }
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
                        this.after_save = None;
                        this.canvas.update(cx, |p, _| p.beside(None));
                        this.after_exit(cx, |this| {
                            if this.editor_closing {
                                this.editor = None;
                                this.editor_closing = false;
                            }
                        });
                        cx.notify();
                    });
                    self.canvas.update(cx, |p, _| p.beside(Some(&e)));
                    self.editor = Some((e, sub));
                }
                (EditorIn::Pick(field), Some((e, _))) => e.update(cx, |e, cx| e.open_picker(&field, window, cx)),
                (EditorIn::Errors(errors), Some((e, _))) => {
                    e.update(cx, |e, cx| e.errors(errors, cx));
                    // (not saved: it stays, with what is wrong)
                    self.after_save = None;
                }
                (EditorIn::Saved, Some((e, _))) => {
                    let e = e.clone();
                    // (saved while the question was open: that answers it)
                    let asked = self.leaving.as_ref().filter(|l| !l.closing).map(|l| l.to);
                    match self.after_save.take().or(asked) {
                        Some(to) => {
                            self.close_leaving(window, cx);
                            self.leave_to(to, Some(e), true, window, cx);
                        }
                        None => e.update(cx, |e, cx| e.done(window, cx)),
                    }
                }
                (EditorIn::Gone(id), Some((e, _))) if !self.editor_closing && e.read(cx).block() == id => {
                    let e = e.clone();
                    // (nothing is left to ask about: what waited for the answer goes on)
                    match self.close_leaving(window, cx) {
                        Some(to) => self.leave_to(to, Some(e), true, window, cx),
                        None => e.update(cx, |e, cx| e.done(window, cx)),
                    }
                }
                (EditorIn::Leave(to), _) => self.turn_to(to, window, cx),
                _ => {}
            }
        }
    }

    /// Turns to page `to`. An open block editor closes; with unsaved changes in it, the user is asked first.
    fn turn_to(&mut self, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        if to != self.page {
            self.leave_for(Goal::Page(to), window, cx);
        }
    }

    fn leave_for(&mut self, to: Goal, window: &mut Window, cx: &mut Context<Self>) {
        self.after_save = None;
        let editor = self.editor.as_ref().filter(|_| !self.editor_closing).map(|(e, _)| e.clone());
        if editor.as_ref().is_some_and(|e| e.read(cx).dirty()) {
            // (asked already: only for another page)
            let back = match self.leaving.take().filter(|l| !l.closing) {
                Some(l) => l.back,
                None => window.focused(cx),
            };
            self.leaving = Some(Leaving { to, back, closing: false });
            cx.notify();
        } else {
            self.leave_to(to, editor, false, window, cx);
        }
    }

    /// Goes to `to` and closes `editor`, which is `saved` or has nothing to save. The keyboard stays where it
    /// was, unless that goes with the editor.
    fn leave_to(
        &mut self,
        to: Goal,
        editor: Option<Entity<EditorSheet>>,
        saved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Goal::Page(page) = to {
            self.page = page;
        }
        if let Some(e) = editor {
            let inside = e.focus_handle(cx).contains_focused(window, cx);
            let at = window.focused(cx).filter(|_| !inside).unwrap_or_else(|| self.focus.clone());
            e.update(cx, |e, cx| if saved { e.done(window, cx) } else { e.close(window, cx) });
            window.focus(&at, cx);
        }
        // (what waits on the canvas is forgotten when another page came instead)
        self.canvas.update(cx, |p, cx| p.answered(to == Goal::Canvas, window, cx));
        cx.notify();
    }

    /// The question about unsaved changes goes (it fades away), and the keyboard is back where it was.
    fn close_leaving(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Goal> {
        let l = self.leaving.as_mut().filter(|l| !l.closing)?;
        l.closing = true;
        let (to, back) = (l.to, l.back.take());
        if let Some(back) = back {
            window.focus(&back, cx);
        }
        self.after_exit(cx, |this| {
            this.leaving.take_if(|l| l.closing);
        });
        cx.notify();
        Some(to)
    }

    fn answer_leaving(&mut self, what: Leave, window: &mut Window, cx: &mut Context<Self>) {
        let Some(to) = self.close_leaving(window, cx) else { return };
        let Some(e) = self.editor.as_ref().filter(|_| !self.editor_closing).map(|(e, _)| e.clone()) else {
            return self.leave_to(to, None, false, window, cx);
        };
        match what {
            // (on with it: the keyboard in the editor)
            Leave::Stay => {
                self.canvas.update(cx, |p, cx| p.answered(false, window, cx));
                let focus = e.focus_handle(cx);
                if !focus.contains_focused(window, cx) {
                    window.focus(&focus, cx);
                }
            }
            Leave::Drop => self.leave_to(to, Some(e), false, window, cx),
            // (there once the core has them; what it refuses is shown in the editor)
            Leave::Save => {
                self.after_save = Some(to);
                e.update(cx, |e, cx| e.save(cx));
            }
        }
    }

    fn leave_dialog(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        use routedock_core::i18n::tr;
        let l = self.leaving.as_ref()?;
        let this = cx.entity().downgrade();
        let answers = [("Keep editing", Leave::Stay), ("Discard", Leave::Drop), ("Save", Leave::Save)];
        Some(ui::dialog::choice(
            "leave-editor",
            tr("Save the changes?"),
            tr("This block has changes that are not saved. Without saving, they are lost."),
            answers.map(|(label, it)| (tr(label).into(), it)),
            !l.closing,
            move |it, window, cx| {
                let _ = this.update(cx, |this, cx| this.answer_leaving(it, window, cx));
            },
        ))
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

    /// What the core tells the window besides the canvas (controller.rs's `ev`s):
    /// messages at the bottom, text onto the clipboard, a QR code, the blocks' latency badges.
    fn core_event(&mut self, v: &serde_json::Value, cx: &mut Context<Self>) {
        use routedock_core::i18n::tr;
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
                self.editor_in.push(EditorIn::Leave(page_of(v["page"].as_u64().unwrap_or(0))));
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
            "file" => self.file.update(cx, |f, cx| f.event(v, cx)),
            "wizard" | "wizard_info" => self.wizard.update(cx, |w, cx| w.core_event(v, cx)),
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
            "pick_programs" => {
                self.editor_in.push(EditorIn::Pick(s("key")));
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
            "form_gone" => {
                self.editor_in.push(EditorIn::Gone(s("id")));
                cx.notify();
            }
            // the speed test: its choices and a run's progress; started from a block's menu here, it comes forward
            "speed_info" | "speed_open" | "speed_start" | "speed_progress" | "speed_result" => {
                if self.speed.update(cx, |p, cx| p.core_event(v, cx)) {
                    self.editor_in.push(EditorIn::Leave(NETWORK_PAGE));
                    self.network.update(cx, |p, cx| p.show_speed(cx));
                    cx.notify();
                }
            }
            "reach" => self.routines.update(cx, |p, cx| p.reached(v, cx)),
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
            // a change was not confirmed: what waited for it waits no more (the board and settings come anew)
            "lock_refused" => {
                self.after_save = None;
                self.settings.update(cx, |p, _| p.save_refused());
                self.wizard.update(cx, |w, cx| w.refused(cx));
                if let Some((e, _)) = &self.editor {
                    e.update(cx, |e, _| e.refused());
                }
            }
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
            "prefabs" => self.canvas.update(cx, |p, _| p.core_prefabs(&v["list"])),
            "rule_test" | "link_check" => self.canvas.update(cx, |p, cx| p.inspect_answer(v, cx)),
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

    /// A narrow window's navigation over the page: a press beside it, Escape and its own button close it.
    fn nav_over(&self, nav: Navigation, shown: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = *Theme::colors(cx);
        let close = ui::IconButton::new("nav-close", "menu", tr("Close navigation"))
            .on_click(cx.listener(|this, _, window, cx| this.close_nav(window, cx)));
        let rail = div()
            .id("nav-rail")
            .debug_selector(|| "nav-rail".into())
            .role(Role::Dialog)
            .aria_label(tr("Navigation"))
            .occlude()
            .on_click(|_, _, cx| cx.stop_propagation())
            .h_full()
            .child(nav.header(close));
        div()
            .id("nav-over")
            .absolute()
            .inset_0()
            .occlude()
            .on_click(cx.listener(|this, _, window, cx| this.close_nav(window, cx)))
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_nav(window, cx);
                }
            }))
            .child(ui::motion::scrim(div().absolute().inset_0().bg(c.scrim.opacity(0.32)), "nav-scrim", shown))
            .child(div().absolute().top_0().bottom_0().left_0().child(ui::motion::appear(
                ui::focus::trap(rail, &self.nav_focus),
                "nav-in",
                shown,
                ui::motion::From::Left(ui::nav::EXPANDED),
            )))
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
        use routedock_core::i18n::tr;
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
            .aria_label(routedock_core::i18n::tr("Opacity"))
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

    fn open_nav(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.nav_from = window.focused(cx);
        self.nav = Some(true);
        self.nav_in = false;
        cx.notify();
    }

    fn close_nav(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.nav != Some(true) {
            return;
        }
        self.nav = Some(false);
        window.focus(&self.nav_from.take().unwrap_or_else(|| self.focus.clone()), cx);
        self.after_exit(cx, |this| {
            if this.nav == Some(false) {
                this.nav = None;
            }
        });
        cx.notify();
    }

    pub fn items() -> Vec<NavItem> {
        [
            ("Home", "home"),
            ("Statistics", "monitoring"),
            ("Connections", "swap_horiz"),
            ("Canvas", "account_tree"),
            ("Routines", "bolt"),
            ("Network", "speed"),
            ("Logs", "description"),
            ("Settings", "settings"),
        ]
        .into_iter()
        .map(|(l, i)| NavItem { label: tr(l).into(), icon: i })
        .collect()
    }

    fn page_view(&self) -> AnyView {
        match self.page {
            0 => self.home.clone().into(),
            STATS_PAGE => self.stats.clone().into(),
            CONNS_PAGE => self.conns.clone().into(),
            CANVAS_PAGE => self.canvas.clone().into(),
            ROUTINES_PAGE => self.routines.clone().into(),
            NETWORK_PAGE => self.network.clone().into(),
            LOGS_PAGE => self.logs.clone().into(),
            _ => self.settings.clone().into(),
        }
    }

    /// "RouteDock · Home"; only the page's name in a `narrow` window, only the app's while the pages are `hidden`.
    fn bar_title(&self, narrow: bool, hidden: bool) -> SharedString {
        let page = &Self::items()[self.page].label;
        match (hidden, narrow) {
            (true, _) => "RouteDock".into(),
            (_, true) => page.clone(),
            _ => format!("RouteDock · {page}").into(),
        }
    }

    fn title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = *Theme::colors(cx);
        let width = f32::from(window.viewport_size().width);
        // (a narrow window: the button for the navigation, and the page's name alone)
        let narrow = SizeClass::of(width).nav() == NavKind::Modal;
        let menu = (narrow && !self.awaiting_core && !self.lock.read(cx).locked()).then(|| {
            let button = ui::IconButton::new("nav-open", "menu", tr("Open navigation"));
            button.on_click(cx.listener(|this, _, window, cx| this.open_nav(window, cx)))
        });
        let hidden = self.awaiting_core || self.lock.read(cx).locked();
        let name = self.bar_title(menu.is_some(), hidden);
        let named = menu.is_some();
        let update = if hidden { None } else { self.settings.read(cx).update_waiting() };
        div()
            .id("titlebar")
            .flex()
            .flex_none()
            .items_center()
            .h(px(48.))
            .w_full()
            .bg(c.surface)
            // (as far in as its icon needs to line up with the others)
            .when_some(menu, |d, b| d.child(div().flex_none().pl(title::start(window) - px(8.)).child(b)))
            .child(
                title::drag(div().id("drag"), window, cx)
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(px(12.))
                    // (the app's icon; right after the menu button, where there is one. A right click on it, or anywhere
                    // on the part the window is moved by, opens the system's window menu)
                    .pl(if named { px(4.) } else { title::start(window) })
                    .child(img("icons/app_squircle.svg").size(px(20.)).flex_none())
                    // (in the narrowest windows the buttons leave no room for a name)
                    .when(named || width >= 420., |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .type_style(typescale::TITLE_SMALL)
                                .text_color(c.on_surface)
                                .child(ui::cut("title", name)),
                        )
                    }),
            )
            // (only while there is a newer version, and then the bar's one filled button; with its word where there is
            // room for it)
            .when_some(update, |d, name| {
                let settings = self.settings.clone();
                let show = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                    settings.update(cx, |p, cx| p.show_update(cx))
                };
                let size = ui::ButtonSize::ExtraSmall;
                let button = if narrow {
                    let style = ui::icon_button::IconButtonStyle::Filled;
                    let b = ui::IconButton::new("title-update", "download", name).style(style);
                    b.size(size).on_click(show).into_any_element()
                } else {
                    let b = ui::Button::new("title-update", tr("Update")).icon("download");
                    b.size(size).on_click(show).into_any_element()
                };
                let place = div().flex_none().px(px(4.)).debug_selector(|| "title-update".into()).child(button);
                d.child(ui::motion::appear(place, "title-update-in", true, ui::motion::From::Fade))
            })
            .when(WindowLook::available(), |d| {
                let pinned = WindowLook::get(cx).pinned;
                d.child(
                    ui::IconButton::new("opacity", "opacity", routedock_core::i18n::tr("Opacity"))
                        .on_click(cx.listener(|this, _, window, cx| this.open_opacity(window, cx))),
                )
                .child(
                    ui::IconButton::new(
                        "pin",
                        "push_pin",
                        routedock_core::i18n::tr(if pinned { "Stop keeping on top" } else { "Keep on top" }),
                    )
                    .selected(pinned)
                    .on_click(move |_, _, cx| WindowLook::set_pinned(!pinned, cx)),
                )
            })
            .when(self.lock.read(cx).can_lock(), |d| {
                let lock = self.lock.clone();
                d.child(
                    ui::IconButton::new("lock-now", "lock", routedock_core::i18n::tr("Lock now"))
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
        self.apply_editor_in(window, cx);
        let c = *Theme::colors(cx);
        let hidden = self.awaiting_core || self.lock.read(cx).locked();
        let width = f32::from(window.viewport_size().width);
        let class = SizeClass::of(width);
        let nav_kind = class.nav();
        let margin = class.margin();

        let nav = Navigation::new(nav_kind, Self::items(), self.page).on_select(cx.listener(
            |this, page: &usize, window, cx| {
                this.close_nav(window, cx);
                this.turn_to(*page, window, cx);
            },
        ));

        // the page fades in, and does not move (M3: between top-level places); keyed by page so each switch replays it
        let page = div().w_full().max_w(px(MAX_CONTENT)).child(self.page_view()).with_spring(
            SharedString::from(format!("page-fade-{}", self.page)),
            SpringAnimation::new(motion::EFFECTS_DEFAULT).to(AnimationPhase(1.0)).from(AnimationPhase(0.0)),
            |d, p| d.opacity(p.0.clamp(0.0, 1.0)),
        );
        // the canvas fills the space (it pans itself), and the settings, the logs and the connections (what is above their lists stays put); the other pages scroll in a centred column
        let full = matches!(self.page, CONNS_PAGE | CANVAS_PAGE | ROUTINES_PAGE | LOGS_PAGE | SETTINGS_PAGE);
        // (each page keeps its own place)
        let scroll = ui::focus::scroll(&format!("content-{}", self.page), window, cx);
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
                    .track_scroll(&scroll)
                    .child(div().flex().justify_center().p(px(margin)).pb(px(margin + 24.)).child(page))
            });

        // the editor: a side sheet over the content on the right, the whole content on a compact window
        let content = div()
            .relative()
            .flex()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .child(content)
            .when(!full, |d| d.child(ui::scrollbar::over(format!("content-{}", self.page), &scroll)))
            .when_some(self.editor.as_ref().map(|(e, _)| e.clone()), |d, e| {
                // (it slides in from the right edge, or rises from below when it is the whole content)
                let w = sheet_width(width);
                let from =
                    if nav_kind == NavKind::Modal { ui::motion::From::Below(48.) } else { ui::motion::From::Right(w) };
                let sheet = div().absolute().top_0().bottom_0().right_0().child(ui::motion::appear(
                    div().size_full().child(e),
                    "editor-sheet",
                    !self.editor_closing,
                    from,
                ));
                d.child(if nav_kind == NavKind::Modal { sheet.left_0() } else { sheet.w(px(w)) })
            });
        let body = div().flex().flex_1().min_h(px(0.));
        let (body, over) = if nav_kind == NavKind::Modal {
            // (asked for as it is drawn: a frame earlier there would be nothing to focus)
            if self.nav == Some(true) && !hidden && !std::mem::replace(&mut self.nav_in, true) {
                ui::focus::enter(&self.nav_focus, window);
            }
            (body.child(content), self.nav.filter(|_| !hidden).map(|shown| self.nav_over(nav, shown, cx)))
        } else {
            // (a window made wider while it was open)
            self.nav = None;
            (body.child(nav).child(content), None)
        };

        let body = if hidden { div().flex_1() } else { body };
        let lock_page = self.settings.read(cx).lock.clone();
        let update = if hidden { None } else { self.settings.update(cx, |p, cx| p.update_dialog(cx)) };
        let question = if hidden { None } else { self.settings.update(cx, |p, cx| p.dialog(cx)) };
        let profile = if hidden { None } else { self.profiles.update(cx, |p, cx| p.dialog(cx)) };
        let routine = if hidden { None } else { self.routines.update(cx, |p, cx| p.dialog(cx)) };
        let welcome = if hidden { None } else { self.welcome.update(cx, |w, cx| w.dialog(cx)) };
        let wizard = if hidden { None } else { self.wizard.update(cx, |w, cx| w.dialog(cx)) };
        let file = if hidden { None } else { self.file.update(cx, |f, cx| f.dialog(window, cx)) };
        let consent = if hidden { None } else { self.settings.update(cx, |p, cx| p.vm_dialog(cx)) };
        let leave = if hidden { None } else { self.leave_dialog(cx) };
        let lock_dialog = if hidden { None } else { lock_page.update(cx, |p, cx| p.dialog(window, cx)) };

        // (what is at the page's lower edge, which a message goes over)
        let under = match self.page {
            CANVAS_PAGE => self.canvas.read(cx).bars() + 16.,
            _ if full => 96.,
            _ => 24.,
        };
        // (in the middle of the content: beside the navigation, and beside the editor while it is open, if there is room)
        let room = self.snack.is_some().then(|| {
            let left = if hidden { 0. } else { ui::nav::width(nav_kind) };
            let beside = !hidden && nav_kind != NavKind::Modal && self.editor.is_some() && !self.editor_closing;
            let sheet = if beside { sheet_width(width) } else { 0. };
            let right = if width - left - sheet >= ui::snackbar::LEAST { sheet } else { 0. };
            [("snack-left", left), ("snack-right", right)].map(|(id, to)| ui::motion::length(id, px(to), window, cx))
        });
        let asked = [update.is_some(), question.is_some(), profile.is_some(), routine.is_some()];
        self.asking = asked.contains(&true)
            || welcome.is_some()
            || wizard.is_some()
            || file.is_some()
            || consent.is_some()
            || lock_dialog.is_some()
            || leave.is_some()
            || self.qr.is_some()
            || over.is_some();

        div()
            .id("root")
            .role(Role::Application)
            .aria_label("RouteDock")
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
            .on_action(cx.listener(|this, to: &crate::GoTo, window, cx| {
                let page = to.0 - 1;
                let picking = this.editor.as_ref().is_some_and(|(e, _)| e.read(cx).picking());
                if page < Self::items().len() && !picking && !this.covered(cx) {
                    this.turn_to(page, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &crate::CloseWindow, window, cx| {
                this.closing(cx);
                window.remove_window();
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
            .when_some(self.snack.clone().zip(room), |d, ((seq, text, error, shown), [left, right])| {
                d.child(
                    div()
                        .absolute()
                        .left(left)
                        .right(right)
                        // (above the canvas's toolbar)
                        .bottom(px(under))
                        .child(ui::snackbar::Snackbar::new(seq, text).error(error).shown(shown).on_close(
                            routedock_core::i18n::tr("Close"),
                            cx.listener(move |this, _: &gpui::ClickEvent, _, cx| this.unsnack(seq, cx)),
                        )),
                )
            })
            .children(wizard)
            .children(file)
            .children(over)
            .children(lock_dialog)
            .children(question)
            .children(profile)
            .children(routine)
            .children(leave)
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

/// Started by RouteDock as its window (ROUTEDOCK_IPC): says hello as the window and keeps the canvas page fed with
/// the core's canvas. Waiting runs on the background pool, so nothing polls; the core going away closes the app.
fn connect_core(
    canvas: gpui::WeakEntity<CanvasPage>,
    speed: gpui::WeakEntity<SpeedPage>,
    cx: &mut Context<AppView>,
) -> Option<crate::panel::link::Sender> {
    std::env::var_os(crate::panel::link::ENV)?;
    let mut link = match crate::panel::link::Link::connect_as(crate::panel::link::Role::Window) {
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
                        routedock_core::i18n::apply(&v);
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
                    routedock_core::i18n::apply(&v);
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
    /// choose programs for this field (a rule for programs was just added)
    Pick(String),
    Saved,
    /// the block with this id is no longer on the board
    Gone(String),
    /// this page was asked for
    Leave(usize),
}

/// What the editor makes room for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Goal {
    Page(usize),
    /// what the canvas keeps waiting: another block's settings, or a menu
    Canvas,
}

/// The question about the editor's unsaved changes, before `to`.
struct Leaving {
    to: Goal,
    /// where the keyboard was
    back: Option<FocusHandle>,
    closing: bool,
}

#[derive(Clone, Copy)]
enum Leave {
    Stay,
    Drop,
    Save,
}

/// the pages, by their place in the navigation (the home page is 0)
const STATS_PAGE: usize = 1;
const CONNS_PAGE: usize = 2;
const CANVAS_PAGE: usize = 3;
const ROUTINES_PAGE: usize = 4;
const NETWORK_PAGE: usize = 5;
const LOGS_PAGE: usize = 6;
const SETTINGS_PAGE: usize = 7;

/// The page the tray means by the number it gives.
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

fn sheet_width(window: f32) -> f32 {
    SHEET_W.min(window - 96.)
}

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

    /// What the window says to the core from here on, once it has been asked to close by its X.
    fn said_on_closing(exits: bool, cx: &mut TestAppContext) -> String {
        use std::io::Read;
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        let (core, mut heard) = crate::panel::link::Sender::heard();
        view.update(cx, |v, cx| {
            v.core = Some(core);
            v.core_settings(&serde_json::json!({"values": {"close_exits": exits}}), cx);
            v.closing(cx);
            v.core = None;
        });
        heard.set_read_timeout(Some(std::time::Duration::from_millis(300))).unwrap();
        let mut buf = [0; 256];
        let n = heard.read(&mut buf).unwrap_or(0);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }

    #[gpui::test]
    fn the_x_quits_the_app_only_when_the_settings_say_so(cx: &mut TestAppContext) {
        assert_eq!(said_on_closing(true, cx).trim(), r#"{"cmd":"quit"}"#);
        assert_eq!(said_on_closing(false, cx), "");
    }

    #[gpui::test]
    fn a_new_rule_for_programs_opens_the_picker(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        view.update(cx, |v, cx| {
            v.core = Some(crate::panel::link::Sender::unheard());
            v.awaiting_core = false;
            let form = serde_json::json!({"ev": "form", "id": "if", "kind": "router", "title": "IF", "dirty": false, "fields": []});
            v.core_event(&form, cx);
            v.core_event(&serde_json::json!({"ev": "pick_programs", "key": "rules.0.match.process_name"}), cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |v, cx| assert!(v.editor.as_ref().unwrap().0.read(cx).picking()));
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
        for (key, page) in [
            ("alt-1", 0),
            ("alt-2", STATS_PAGE),
            ("alt-8", SETTINGS_PAGE),
            ("alt-9", SETTINGS_PAGE),
            ("alt-4", CANVAS_PAGE),
        ] {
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
    fn a_narrow_windows_navigation_opens_over_the_page(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
            crate::bind_keys(cx);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        // (what the core says first)
        view.update(cx, |v, cx| {
            v.awaiting_core = false;
            cx.notify();
        });
        cx.simulate_resize(gpui::size(px(400.), px(700.)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("nav-rail").is_none());
        let settle = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.executor().advance_clock(ui::motion::EXIT * 2);
            cx.run_until_parked();
        };
        let start = cx.update(|window, _| title::start(window));
        let (menu, none) = (gpui::point(start + px(12.), px(24.)), gpui::Modifiers::default());
        cx.simulate_click(menu, none);
        settle(cx);
        let rail = cx.debug_bounds("nav-rail").unwrap();
        assert_eq!((rail.left(), rail.size.width, rail.size.height), (px(0.), px(240.), px(700.)));
        // the keyboard is in it, every page is there, and choosing one closes it
        cx.simulate_keystrokes("tab end enter");
        // (a press of Enter is done when it is let go)
        cx.simulate_event(gpui::KeyUpEvent { keystroke: gpui::Keystroke::parse("enter").unwrap() });
        settle(cx);
        view.read_with(cx, |v, _| assert_eq!((v.page, v.nav), (SETTINGS_PAGE, None)));
        // its button, a press beside it and Escape close it, and the page stays
        for close in [Some(menu), Some(gpui::point(px(380.), px(300.))), None] {
            cx.simulate_click(menu, none);
            settle(cx);
            view.read_with(cx, |v, _| assert_eq!(v.nav, Some(true)));
            match close {
                Some(at) => cx.simulate_click(at, none),
                None => cx.simulate_keystrokes("escape"),
            }
            settle(cx);
            view.read_with(cx, |v, _| assert_eq!((v.page, v.nav), (SETTINGS_PAGE, None), "{close:?}"));
        }
        // made wide, it is beside the page again
        cx.simulate_click(menu, none);
        cx.simulate_resize(gpui::size(px(900.), px(700.)));
        settle(cx);
        view.read_with(cx, |v, _| assert_eq!(v.nav, None));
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
    fn a_proxy_is_made_step_by_step(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
            crate::bind_keys(cx);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        cx.simulate_resize(gpui::size(px(900.), px(900.)));
        view.update(cx, |v, cx| {
            v.awaiting_core = false;
            v.home.update(cx, |_, cx| cx.emit(crate::pages::home::Open::NewProxy));
        });
        let settle = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.run_until_parked();
        };
        let press = |keys: &str, cx: &mut gpui::VisualTestContext| {
            cx.simulate_keystrokes(keys);
            cx.simulate_event(gpui::KeyUpEvent { keystroke: gpui::Keystroke::parse("enter").unwrap() });
            settle(cx);
        };
        settle(cx);
        view.read_with(cx, |v, _| assert!(v.asking && v.page == 0));
        view.update(cx, |v, cx| {
            let info = serde_json::json!({"ev": "wizard_info", "port": 7891, "exits": [], "pc": "", "pc_can": true, "password": "x"});
            v.core_event(&info, cx)
        });
        // the first choice has the keyboard; the buttons come after the list
        press("tab tab enter", cx);
        // each step starts in its own content: the share link's row, then its field
        press("down down enter", cx);
        view.read_with(cx, |v, cx| assert!(v.wizard.read(cx).at(crate::work::wizard::Step::Exit)));
        press("up enter", cx);
        cx.simulate_keystrokes("tab");
        cx.simulate_input("trojan://pw@a.example:443#T");
        settle(cx);
        // Enter in a field goes on
        press("enter", cx);
        view.read_with(cx, |v, cx| assert!(v.wizard.read(cx).at(crate::work::wizard::Step::Name)));
        press("enter", cx);
        view.read_with(cx, |v, cx| assert!(v.wizard.read(cx).at(crate::work::wizard::Step::Making)));
        view.update(cx, |v, cx| {
            let made = serde_json::json!({"ev": "wizard", "stage": "made", "id": "a", "address": {"host": "127.0.0.1", "port": 7891}});
            v.core_event(&made, cx)
        });
        settle(cx);
        view.read_with(cx, |v, cx| assert!(v.wizard.read(cx).at(crate::work::wizard::Step::Done)));
        cx.simulate_keystrokes("escape");
        cx.executor().advance_clock(ui::motion::EXIT * 2);
        settle(cx);
        view.read_with(cx, |v, _| assert!(!v.asking));
    }

    /// A settings file with the keyboard alone: saved under a password typed twice; opened with its own, refused,
    /// shown, used.
    #[gpui::test]
    fn a_settings_file_is_saved_and_opened(cx: &mut TestAppContext) {
        use serde_json::json;
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            crate::bind_keys(cx);
            ui::text_field::bind_keys(cx);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        cx.simulate_resize(gpui::size(px(900.), px(900.)));
        let (core, heard) = crate::panel::link::Sender::heard();
        heard.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        let mut heard = std::io::BufReader::new(heard);
        view.update(cx, |v, cx| {
            v.awaiting_core = false;
            v.file = cx.new(|_| FileView::new(Some(core)));
        });
        let settle = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.run_until_parked();
        };
        let at = |cx: &gpui::VisualTestContext| view.read_with(cx, |v, cx| v.file.read(cx).at());
        let tell = |ev: serde_json::Value, cx: &mut gpui::VisualTestContext| {
            view.update(cx, |v, cx| {
                v.core_event(&ev, cx);
                cx.notify();
            });
            settle(cx);
        };
        let mut said = || {
            let mut line = String::new();
            std::io::BufRead::read_line(&mut heard, &mut line).unwrap();
            serde_json::from_str::<serde_json::Value>(&line).unwrap()
        };

        let dir = std::env::temp_dir();
        let new = json!({"ev": "file", "stage": "new", "kind": "settings", "sealed": true, "dir": dir.to_string_lossy(),
            "name": "a.rdconf"});
        tell(new, cx);
        assert_eq!(at(cx), Some(0));
        // (the second one is missing, then another: nothing happens)
        cx.simulate_input("correct horse");
        cx.simulate_keystrokes("enter tab tab");
        cx.simulate_input("correct hose");
        cx.simulate_keystrokes("enter");
        settle(cx);
        assert!(!cx.did_prompt_for_new_path());
        cx.simulate_keystrokes("backspace backspace");
        cx.simulate_input("rse");
        cx.simulate_keystrokes("enter");
        settle(cx);
        cx.simulate_new_path_selection(|dir| Some(dir.join("a.rdconf")));
        settle(cx);
        let v = said();
        assert_eq!(
            (v["cmd"].as_str(), v["kind"].as_str(), v["password"].as_str()),
            (Some("file_save"), Some("settings"), Some("correct horse"))
        );
        assert!(v["path"].as_str().unwrap().ends_with("a.rdconf"));
        assert_eq!(at(cx), None);

        let locked = json!({"ev": "file", "stage": "locked", "kind": "settings", "path": "C:/x/a.rdconf",
            "meta": {"app": "RouteDock", "app_version": "4.6.0", "created": 1_798_243_200}});
        tell(locked.clone(), cx);
        cx.simulate_input("wrong");
        cx.simulate_keystrokes("enter enter");
        assert_eq!(said(), json!({"cmd": "file_open", "path": "C:/x/a.rdconf", "password": "wrong"}));
        tell(json!({"ev": "file", "stage": "refused", "path": "C:/x/a.rdconf", "text": "Wrong"}), cx);
        assert_eq!(at(cx), Some(1));
        cx.simulate_input("!");
        cx.simulate_keystrokes("enter");
        assert_eq!(said()["password"], "wrong!");
        tell(
            json!({"ev": "file", "stage": "ready", "kind": "settings", "path": "C:/x/a.rdconf", "cards": 2, "exits": 1, "others": 0,
            "servers": "a.example", "profiles": 2, "snippets": 0, "prefabs": 1, "cautions": ["Watch out"]}),
            cx,
        );
        assert_eq!(at(cx), Some(2));
        // Escape puts it away, here and in the core
        cx.simulate_keystrokes("escape");
        assert_eq!(said(), json!({"cmd": "file_close"}));
        assert_eq!(at(cx), None);
        // a snippet's needs no password, but a short one is none; a file without one is shown at once
        let new = json!({"ev": "file", "stage": "new", "kind": "snippet", "what": 3, "title": "Ads", "name": "Ads.rdsnippet",
            "sealed": false, "cards": 0, "exits": 1, "others": 1, "servers": ""});
        tell(new, cx);
        cx.simulate_input("short");
        cx.simulate_keystrokes("enter");
        settle(cx);
        assert!(!cx.did_prompt_for_new_path());
        cx.simulate_keystrokes("secondary-a backspace enter");
        settle(cx);
        cx.simulate_new_path_selection(|dir| Some(dir.join("Ads.rdsnippet")));
        settle(cx);
        let v = said();
        assert_eq!(
            (v["kind"].as_str(), v["what"].as_u64(), v["title"].as_str(), v["password"].as_str()),
            (Some("snippet"), Some(3), Some("Ads"), Some(""))
        );
        let ready = json!({"ev": "file", "stage": "ready", "kind": "prefab", "title": "Way", "there": true,
            "path": "C:/x/Way.rdprefab", "cards": 1, "exits": 1, "others": 0, "servers": "", "cautions": []});
        tell(ready, cx);
        assert_eq!(at(cx), Some(2));
        view.update_in(cx, |v, window, cx| v.file.update(cx, |f, cx| f.apply("add", window, cx)));
        assert_eq!(said(), json!({"cmd": "file_apply", "how": "add"}));
        settle(cx);
        // the lock takes it away with what was typed
        tell(locked, cx);
        assert_eq!(at(cx), Some(1));
        tell(json!({"ev": "lock", "lock": {"enabled": true, "locked": true}}), cx);
        assert_eq!(at(cx), None);
    }

    #[gpui::test]
    fn a_message_is_in_the_middle_of_what_the_editor_leaves(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        view.update(cx, |v, _| {
            v.core = Some(crate::panel::link::Sender::unheard());
            v.awaiting_core = false;
        });
        let form = serde_json::json!({"ev": "form", "id": "a", "kind": "outbound", "fields": []});
        // (the window's width, the navigation's, and the editor's where a message fits beside it)
        for (w, nav, sheet) in [(1300., 240., 400.), (1000., 96., 400.), (700., 96., 0.), (500., 0., 0.)] {
            cx.simulate_resize(gpui::size(px(w), px(800.)));
            view.update(cx, |v, cx| v.snack("Saved", false, 60.0, cx));
            let middle = |cx: &mut gpui::VisualTestContext| {
                cx.executor().advance_clock(ui::motion::EXIT * 2);
                cx.run_until_parked();
                f32::from(cx.debug_bounds("snackbar").unwrap().center().x)
            };
            let near = |a: f32, b: f32| assert!((a - b).abs() < 1.0, "{w}: {a} {b}");
            near(middle(cx), (nav + w) / 2.0);
            view.update(cx, |v, cx| v.core_event(&form, cx));
            near(middle(cx), (nav + w - sheet) / 2.0);
            view.update(cx, |v, cx| v.core_event(&serde_json::json!({"ev": "form_saved"}), cx));
            near(middle(cx), (nav + w) / 2.0);
            view.read_with(cx, |v, _| assert!(v.editor.is_none()));
        }
    }

    #[gpui::test]
    fn another_page_closes_the_editor_and_asks_about_its_changes(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
            crate::bind_keys(cx);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        let (core, heard) = crate::panel::link::Sender::heard();
        heard.set_read_timeout(Some(std::time::Duration::from_millis(100))).unwrap();
        // the editor's commands since the last time
        let sent = || {
            let (mut all, mut buf) = (vec![], [0; 4096]);
            while let Ok(n @ 1..) = std::io::Read::read(&mut &heard, &mut buf) {
                all.extend_from_slice(&buf[..n]);
            }
            let said = String::from_utf8(all).unwrap();
            let said = said.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["cmd"].clone());
            said.filter(|c| c.as_str().unwrap().starts_with("edit_")).collect::<Vec<_>>()
        };
        view.update(cx, |v, _| (v.core, v.awaiting_core) = (Some(core), false));
        let wait = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            // (a dialog takes the keyboard a frame after it is drawn)
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.executor().advance_clock(ui::motion::EXIT * 2);
            cx.run_until_parked();
        };
        let says = |v: serde_json::Value, cx: &mut gpui::VisualTestContext| {
            view.update(cx, |view, cx| view.core_event(&v, cx));
            wait(cx);
        };
        // on the canvas with the editor open
        let open = |dirty: bool, cx: &mut gpui::VisualTestContext| {
            view.update(cx, |v, _| v.page = CANVAS_PAGE);
            says(serde_json::json!({"ev": "form", "id": "a", "kind": "outbound", "dirty": dirty, "fields": []}), cx);
            view.read_with(cx, |v, _| assert!(v.editor.is_some() && !v.editor_closing));
        };
        // (the page, whether the editor is open, whether it asks)
        let now = |cx: &mut gpui::VisualTestContext| {
            view.read_with(cx, |v, _| (v.page, v.editor.is_some(), v.leaving.is_some()))
        };
        let answer = |it: Leave, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| view.update(cx, |v, cx| v.answer_leaving(it, window, cx)));
            wait(cx);
        };
        let go = serde_json::json!({"ev": "go", "page": 2});
        // nothing to save: closed, by the tray's way and by the keys
        open(false, cx);
        says(go.clone(), cx);
        assert_eq!(now(cx), (LOGS_PAGE, false, false));
        open(false, cx);
        cx.simulate_keystrokes("alt-2");
        wait(cx);
        assert_eq!((now(cx), sent()), ((STATS_PAGE, false, false), vec!["edit_close".into(); 2]));
        // changes: asked, and Escape goes on with them; the canvas's own place asks nothing
        open(true, cx);
        cx.simulate_keystrokes("alt-4");
        assert_eq!(now(cx), (CANVAS_PAGE, true, false));
        cx.simulate_keystrokes("alt-2");
        wait(cx);
        assert_eq!(now(cx), (CANVAS_PAGE, true, true));
        cx.simulate_keystrokes("escape");
        wait(cx);
        assert_eq!((now(cx), sent()), ((CANVAS_PAGE, true, false), vec![]));
        cx.update(|window, cx| {
            let editor = view.read(cx).editor.as_ref().unwrap().0.focus_handle(cx);
            assert!(editor.contains_focused(window, cx), "the keyboard is in the editor again");
        });
        // dropped
        says(go.clone(), cx);
        answer(Leave::Drop, cx);
        assert_eq!((now(cx), sent()), ((LOGS_PAGE, false, false), vec!["edit_close".into()]));
        // saved: there once the core has them, and not when it refuses
        open(true, cx);
        says(go.clone(), cx);
        answer(Leave::Save, cx);
        assert_eq!((now(cx), sent()), ((CANVAS_PAGE, true, false), vec!["edit_save".into()]));
        says(serde_json::json!({"ev": "form_errors", "errors": ["No"]}), cx);
        says(serde_json::json!({"ev": "form_saved"}), cx);
        assert_eq!(now(cx), (CANVAS_PAGE, false, false), "a later save does not turn the page");
        open(true, cx);
        says(go.clone(), cx);
        answer(Leave::Save, cx);
        says(serde_json::json!({"ev": "form_saved"}), cx);
        assert_eq!(now(cx), (LOGS_PAGE, false, false));
        // saved while it asks: that answers it
        open(true, cx);
        says(go, cx);
        assert_eq!(now(cx), (CANVAS_PAGE, true, true));
        says(serde_json::json!({"ev": "form_saved"}), cx);
        assert_eq!(now(cx), (LOGS_PAGE, false, false));
    }

    #[gpui::test]
    fn the_canvas_asks_about_the_editors_changes_first(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
            crate::bind_keys(cx);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        let (core, heard) = crate::panel::link::Sender::heard();
        heard.set_read_timeout(Some(std::time::Duration::from_millis(100))).unwrap();
        // which blocks' settings were asked for since the last time
        let asked_for = || {
            let (mut all, mut buf) = (vec![], [0; 4096]);
            while let Ok(n @ 1..) = std::io::Read::read(&mut &heard, &mut buf) {
                all.extend_from_slice(&buf[..n]);
            }
            let said = String::from_utf8(all).unwrap();
            let said = said.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap());
            said.filter(|v| v["action"] == "edit" || v["cmd"] == "edit_open")
                .map(|v| v["key"].as_str().or(v["id"].as_str()).unwrap().to_string())
                .collect::<Vec<_>>()
        };
        view.update(cx, |v, cx| {
            v.canvas.update(cx, |p, _| p.attach_core(core.clone()));
            (v.core, v.awaiting_core, v.page) = (Some(core), false, CANVAS_PAGE);
        });
        let wait = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.executor().advance_clock(ui::motion::EXIT * 2);
            cx.run_until_parked();
        };
        let says = |v: serde_json::Value, cx: &mut gpui::VisualTestContext| {
            view.update(cx, |view, cx| view.core_event(&v, cx));
            wait(cx);
        };
        let node = |key: &str, x: i32| serde_json::json!({"key": key, "kind": 0, "title": key, "x": x, "y": 0});
        let board = serde_json::json!({"nodes": [node("a", 0), node("b", 400)], "links": []});
        view.update(cx, |v, cx| v.canvas.update(cx, |p, cx| p.core_canvas(&board, cx)));
        wait(cx);
        let edit = |dirty: bool, cx: &mut gpui::VisualTestContext| {
            says(serde_json::json!({"ev": "form", "id": "a", "kind": "inbound", "dirty": dirty, "fields": []}), cx);
        };
        let open = |key: &str, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                let canvas = view.read(cx).canvas.clone();
                canvas.update(cx, |p, cx| p.open_key(key, window, cx));
            });
            wait(cx);
        };
        let answer = |it: Leave, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| view.update(cx, |v, cx| v.answer_leaving(it, window, cx)));
            wait(cx);
        };
        // (whether the editor is open, whether it asks, whether a menu is open)
        let now = |cx: &mut gpui::VisualTestContext| {
            view.read_with(cx, |v, cx| (v.editor.is_some(), v.leaving.is_some(), v.canvas.read(cx).menu_open()))
        };
        let b = || vec!["b".to_string()];
        // nothing to save: at once
        edit(false, cx);
        open("b", cx);
        assert_eq!((now(cx), asked_for()), ((true, false, false), b()));
        // its own block, with changes: nothing happens to them
        edit(true, cx);
        open("a", cx);
        assert_eq!((now(cx), asked_for()), ((true, false, false), vec![]));
        // another block: asked, and "keep editing" forgets it
        open("b", cx);
        assert_eq!((now(cx), asked_for()), ((true, true, false), vec![]));
        answer(Leave::Stay, cx);
        assert_eq!((now(cx), asked_for()), ((true, false, false), vec![]));
        // given up: the other block's settings
        open("b", cx);
        answer(Leave::Drop, cx);
        assert_eq!((now(cx), asked_for()), ((false, false, false), b()));
        // a menu (a right click beside the blocks): there once the changes are saved
        edit(true, cx);
        cx.simulate_mouse_down(gpui::point(px(300.), px(500.)), gpui::MouseButton::Right, Default::default());
        wait(cx);
        assert_eq!(now(cx), (true, true, false));
        answer(Leave::Save, cx);
        assert_eq!(now(cx), (true, false, false));
        says(serde_json::json!({"ev": "form_saved"}), cx);
        assert_eq!(now(cx), (false, false, true));
        view.read_with(cx, |v, _| assert_eq!(v.page, CANVAS_PAGE));
        // the board changed: the open editor follows, a closed one stays closed
        let followed = |id: &str, cx: &mut gpui::VisualTestContext| {
            let v = serde_json::json!({"ev": "form", "id": id, "kind": "inbound", "dirty": false, "fields": [],
                "board": {"moved": false}});
            says(v, cx);
        };
        followed("a", cx);
        assert!(!now(cx).0);
        edit(true, cx);
        followed("b", cx);
        view.read_with(cx, |v, cx| assert_eq!(v.editor.as_ref().unwrap().0.read(cx).block(), "a"));
        // a save whose confirmation was given up does not turn the page after a later one
        says(serde_json::json!({"ev": "go", "page": 2}), cx);
        answer(Leave::Save, cx);
        says(serde_json::json!({"ev": "lock_refused"}), cx);
        assert!(view.read_with(cx, |v, _| v.after_save.is_none() && v.editor.is_some()));
        // the block is gone: so is its editor, without a question
        says(serde_json::json!({"ev": "form_gone", "id": "b"}), cx);
        assert!(now(cx).0);
        says(serde_json::json!({"ev": "form_gone", "id": "a"}), cx);
        assert_eq!((now(cx).0, now(cx).1), (false, false));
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
    fn the_title_bar_names_the_page(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        view.update(cx, |v, _| {
            v.page = SETTINGS_PAGE;
            let page = AppView::items()[SETTINGS_PAGE].label.clone();
            assert_eq!(v.bar_title(false, false), format!("RouteDock · {page}"));
            assert_eq!(v.bar_title(true, false), page);
            assert_eq!(v.bar_title(false, true), "RouteDock");
        });
    }

    #[gpui::test]
    fn the_title_bar_has_a_button_for_a_newer_version(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let t = Theme::build(Default::default(), cx.window_appearance());
            cx.set_global(t);
            cx.set_reduce_motion(true);
        });
        let (view, cx) = cx.add_window_view(AppView::new);
        let news = |view: &Entity<AppView>, release: serde_json::Value, cx: &mut gpui::VisualTestContext| {
            let v = serde_json::json!({"ev": "update", "update": {"release": release, "current": "4.0.0"}});
            view.update(cx, |v2, cx| {
                v2.awaiting_core = false;
                v2.settings.update(cx, |p, cx| p.update_event(&v, cx));
            });
            cx.run_until_parked();
        };
        news(&view, serde_json::Value::Null, cx);
        assert!(cx.debug_bounds("title-update").is_none());
        news(&view, serde_json::json!({"version": "4.1.0", "notes": ""}), cx);
        // (a narrow window: its icon alone; else the word beside it)
        let mut wide = |width: f32| {
            cx.simulate_resize(gpui::size(px(width), px(700.)));
            cx.run_until_parked();
            f32::from(cx.debug_bounds("title-update").unwrap().size.width)
        };
        let (narrow, word) = (wide(500.), wide(900.));
        assert!(narrow == 40. && word > 70., "{narrow} {word}");
        let at = cx.debug_bounds("title-update").unwrap().center();
        cx.simulate_click(at, gpui::Modifiers::default());
        cx.run_until_parked();
        view.update(cx, |v, cx| assert!(v.settings.update(cx, |p, cx| p.update_dialog(cx)).is_some()));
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
