//! Desktop shortcuts (`routedock_core::shortcut`): made from a block's or routine's menu, and run when one is opened.
//! While the tray is locked the action waits for a window that asks for the lock (routedock-ui with ROUTEDOCK_ASK, a
//! client that says `ask`); what is given there does this one action and leaves everything locked.

use super::*;
use routedock_core::lock::{self, Keys, Secret, Vault};
use routedock_core::shortcut::{self, Kind, Shortcut, Shown};

/// The desktop shortcuts' icons: green while the card or switch is on, red while it is off. Told from the core's
/// thread, done on one of its own (files and the shell).
#[derive(Default)]
pub(super) struct Icons {
    told: Option<Shown>,
    to: Option<(Sender<Shown>, std::thread::JoinHandle<()>)>,
}

impl Icons {
    fn tell(&mut self, dir: Option<PathBuf>, shown: Shown) {
        if self.told.as_ref() == Some(&shown) {
            return;
        }
        if self.to.is_none() {
            let (Some(dir), Ok(exe)) = (dir, std::env::current_exe()) else { return };
            let (tx, rx) = channel::<Shown>();
            let work = std::thread::spawn(move || {
                // (what follows quickly is one change; longer at the start, until handed over cards are taken in)
                let mut wait = Duration::from_secs(2);
                while let Ok(mut shown) = rx.recv() {
                    let until = Instant::now() + wait;
                    while let Ok(newer) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                        shown = newer;
                    }
                    wait = Duration::from_millis(200);
                    shortcut::show(&dir, &exe, &shown);
                }
            });
            self.to = Some((tx, work));
        }
        if let Some((tx, _)) = &self.to {
            let _ = tx.send(shown.clone());
        }
        self.told = Some(shown);
    }

    /// The last ones are set (RouteDock is quitting), or it takes too long.
    fn finish(&mut self, timeout: Duration) {
        let Some((tx, work)) = self.to.take() else { return };
        drop(tx);
        let end = Instant::now() + timeout;
        while !work.is_finished() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// an action that waits for the lock
pub(super) struct Waiting {
    what: Shortcut,
    /// RouteDock was started for it
    fresh: bool,
}

impl Controller {
    /// where shortcuts go; None: they cannot be made here
    fn desktop(&self) -> Option<PathBuf> {
        self.hooks.desktop.clone().or_else(shortcut::desktop)
    }

    fn shortcuts_shown(&self) -> Shown {
        let on = |id: &&str| matches!(self.manager.state(id), State::Running | State::Starting);
        let cards = self.proxies.iter().filter_map(|p| p["id"].as_str()).filter(on).map(String::from).collect();
        let switches = &self.quick.locked().switches;
        let switches = switches.iter().filter(|s| s.2).map(|s| s.0.clone()).collect();
        Shown { cards, switches: self.lock.data_open.then_some(switches) }
    }

    /// A card or a switch may have changed: the icons on the desktop follow.
    pub(super) fn shortcut_icons(&mut self) {
        if !cfg!(windows) {
            return;
        }
        let (dir, shown) = (self.desktop(), self.shortcuts_shown());
        self.icons.tell(dir, shown);
    }

    /// RouteDock is quitting: no card runs any more (`handed`: they run on, for the next copy).
    pub(super) fn shortcut_icons_quit(&mut self, handed: bool) {
        if cfg!(windows) && !handed {
            let (dir, shown) = (self.desktop(), Shown { cards: HashSet::new(), ..self.shortcuts_shown() });
            self.icons.tell(dir, shown);
        }
        self.icons.finish(Duration::from_secs(2));
    }

    fn shortcut_name(&self, kind: Kind, id: &str) -> Option<String> {
        match kind {
            Kind::Switch => self.quick.locked().switches.iter().find(|s| s.0 == id).map(|s| s.1.clone()),
            Kind::Card => self.proxy(id).and_then(|p| p["name"].as_str()).map(String::from),
            Kind::Routine => {
                let list = routedock_core::routines::load(&self.glob);
                list.iter().find(|r| r.id == id).map(routedock_core::routines::title)
            }
        }
    }

    /// a card's or switch block's menu: "Make a desktop shortcut"
    pub(super) fn shortcut_on_block(&self, node: &mut Value) {
        if (cfg!(windows) || self.hooks.desktop.is_some())
            && let Some(head) = node["menu"]["head"].as_array_mut()
        {
            head.push(json!({"action": "shortcut", "title": tr("Make a desktop shortcut")}));
        }
    }

    /// Makes the shortcut and tells window `n`.
    pub(super) fn shortcut_make(&mut self, n: u64, kind: Kind, id: &str) {
        let name = self.shortcut_name(kind, id).unwrap_or_default();
        let (Some(what), Some(dir)) = (Shortcut::new(kind.key(), id, &name), self.desktop()) else { return };
        let icon = self.shortcuts_shown().icon(kind, id).unwrap_or_else(|| shortcut::icon(kind, false));
        let tx = self.tx.clone();
        // (the shell's COM objects want a thread of their own)
        std::thread::spawn(move || {
            let made = std::env::current_exe()
                .map_err(|e| e.to_string())
                .and_then(|exe| shortcut::create(&dir, &exe, &what, icon));
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                let msg = match made {
                    Ok(path) => {
                        let file = path.file_stem().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                        json!({"ev": "info", "message": tr("'{name}' is on the desktop now").replace("{name}", &file)})
                    }
                    Err(e) => {
                        json!({"ev": "error", "message": tr("Could not make the shortcut: {e}").replace("{e}", &e)})
                    }
                };
                c.send_to(n, &msg);
            })));
        });
    }

    /// A shortcut was opened. `fresh`: RouteDock was started for it.
    pub(super) fn shortcut_open(&mut self, mut what: Shortcut, fresh: bool) {
        if !self.tray_locked() {
            return self.shortcut_run(&what, fresh);
        }
        // (its name now; the one in the shortcut while the settings cannot be read)
        if let Some(name) = self.shortcut_name(what.kind, &what.id) {
            what.name = name;
        }
        if let Some(key) = what.key.take() {
            let tx = self.tx.clone();
            // (it may be on a drive that takes its time)
            std::thread::spawn(move || {
                let secret = Secret::of(lock::Kind::KeyFile.name(), &key);
                let _ =
                    tx.send(Msg::Work(Box::new(move |c: &mut Controller| c.shortcut_with_key(what, fresh, secret))));
            });
            return;
        }
        self.shortcut = Some(Waiting { what, fresh });
        let asking: Vec<u64> = self.clients.iter().filter(|(_, c)| c.ready && c.ask).map(|(n, _)| *n).collect();
        if asking.is_empty() {
            (self.hooks.ask)();
        }
        for n in asking {
            let msg = json!({"ev": "ask", "text": self.shortcut_text()});
            self.send_to(n, &msg);
        }
    }

    /// The key file given with a shortcut was read (None: it could not be). Right: the action is done and all stays
    /// locked. Anything else asks as without it: a wrong file, a two-step code, a wait after wrong tries.
    fn shortcut_with_key(&mut self, what: Shortcut, fresh: bool, secret: Option<Secret>) {
        if self.tray_locked() {
            // (a wrong file is not counted as a try: an old shortcut opened a few times would wipe the settings, and
            // whoever can start one can try files on the lock file itself as well)
            let opened = secret.zip(Vault::load(&self.lock_dir()).ok()).and_then(|(secret, vault)| {
                let keys = (vault.wait_left(lock::now()) == 0).then(|| vault.open(&secret).ok()).flatten()?;
                (!vault.otp_needed(&keys, false)).then_some(keys)
            });
            if let Some(keys) = opened {
                return self.shortcut_with(Waiting { what, fresh }, keys);
            }
            self.app_log(Level::Warn, &tr("The key file given with a shortcut did not open the lock"));
        }
        self.shortcut_open(what, fresh);
    }

    /// what the asking window says will be done
    pub(super) fn shortcut_text(&self) -> String {
        self.shortcut.as_ref().map(|w| w.what.text()).unwrap_or_default()
    }

    fn shortcut_run(&mut self, what: &Shortcut, fresh: bool) {
        let id = what.id.as_str();
        let gone = |text: &str| tr(text).replace("{name}", &what.name);
        let known = self.shortcut_name(what.kind, id);
        let known_switch = what.kind == Kind::Switch && known.is_some();
        let said = match (what.kind, known) {
            (Kind::Switch, None) => gone("No switch '{name}'"),
            (Kind::Card, None) => gone("No card '{name}'"),
            (Kind::Routine, None) => gone("No routine '{name}'"),
            (Kind::Switch, Some(_)) => self.ctl_run(&["switch".into(), id.into(), "toggle".into()]).1,
            (Kind::Routine, Some(_)) => self.routine_run(id).unwrap_or_else(|e| e),
            (Kind::Card, Some(name)) => {
                let on = matches!(self.manager.state(id), State::Running | State::Starting);
                let text = if !on && self.proxy(id).is_some_and(|p| p["unlinked"] == json!(true)) {
                    "'{name}' leads to no exit: it cannot start"
                } else {
                    // (started for this: a card that starts by itself is on its way already, and not stopped again)
                    if !(on && fresh) {
                        self.toggle(id);
                    }
                    if on && !fresh { "Stopped '{name}'" } else { "Started '{name}'" }
                };
                tr(text).replace("{name}", &name)
            }
        };
        // (the system's notice also with a window open, which may be behind others; without one a switch has told
        // its change that way itself)
        if known_switch && !self.has_window() {
            return;
        }
        (self.hooks.notify)(&said);
    }

    fn shortcut_done(&mut self) {
        let asking: Vec<u64> = self.clients.iter().filter(|(_, c)| c.ready && c.ask).map(|(n, _)| *n).collect();
        for n in asking {
            self.send_to(n, &json!({"ev": "ask_done"}));
        }
    }

    /// The action, and nothing else is unlocked. Settings that were still closed are read for it, as a trusted
    /// network does (the cards start).
    fn shortcut_with(&mut self, w: Waiting, keys: Keys) {
        let mut fresh = w.fresh;
        self.app_log(Level::Info, &tr("Unlocked for one action: {what}").replace("{what}", &w.what.text()));
        if !self.lock.data_open {
            let Ok(vault) = Vault::load(&self.lock_dir()) else { return };
            self.lock_opened_alone(keys, &vault);
            fresh = true;
        }
        self.shortcut_run(&w.what, fresh);
    }

    /// The asking window's way (and code) was right.
    pub(super) fn shortcut_unlocked(&mut self, keys: Keys) {
        if let Some(w) = self.shortcut.take() {
            self.shortcut_with(w, keys);
        }
        self.shortcut_done();
    }

    /// The tray was unlocked elsewhere while a window asks: nothing to ask for any more.
    pub(super) fn shortcut_lock_changed(&mut self) {
        if self.shortcut.is_none() || self.tray_locked() || !self.clients.values().any(|c| c.ready && c.ask) {
            return;
        }
        if let Some(w) = self.shortcut.take() {
            self.shortcut_run(&w.what, w.fresh);
        }
        self.shortcut_done();
    }

    /// The asking window closed: given up.
    pub(super) fn shortcut_given_up(&mut self) {
        if !self.clients.values().any(|c| c.ask) {
            self.shortcut = None;
        }
    }
}
