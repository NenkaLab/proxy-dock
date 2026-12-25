//! The app lock's side of the controller (Settings > App lock and security): the settings stay encrypted until a
//! way to unlock is given; the window and the tray panel stay locked until the user is back; every settings change
//! is confirmed (once per few minutes), and with the admin lock on only the admin's ways confirm it.
//!
//! Three states: the data (the settings can be read: the cards run), the use (the window and panel can be worked)
//! and the change (settings may be changed: a confirmation in the last few minutes). The keys themselves are in
//! `routedock_core::lock`: the data key for as long as the data is open, the admin key only during the grace.

use super::*;
use routedock_core::lock::{self, Keys, Kind, Policy, Secret, UnlockError, Vault};

/// commands the window sends that change settings: confirmed first
const CHANGE_CMDS: [&str; 58] = [
    "wizard_make",
    "settings_save",
    "routines_save",
    "routine_run",
    "shortcut_make",
    "hotkey_set",
    "profile_save",
    "profile_load",
    "profile_delete",
    "snippet_save",
    "snippet_delete",
    "file_apply",
    "file_save",
    "prefab_make",
    "prefab_apply",
    "prefab_update",
    "prefab_revert",
    "prefab_detach",
    "prefab_delete",
    "log_files_delete",
    "note",
    "undo",
    "redo",
    "add",
    "node_action",
    "connect",
    "disconnect",
    "lane_map",
    "line",
    "line_shape",
    "delete",
    "duplicate",
    "rename",
    "color",
    "fill",
    "group",
    "ungroup",
    "group_delete",
    "group_color",
    "group_add",
    "group_remove",
    "group_port_add",
    "edit_save",
    "edit_action",
    "test_site_add",
    "test_site_remove",
    "conn_method",
    "speed_server_add",
    "speed_server_remove",
    "startup",
    "startup_window",
    "startup_hidden",
    "firewall",
    "firewall_allow",
    "update_install",
    "update_download",
    "pc_restore",
    "sub_serve_rotate",
];

/// commands a locked window may still send (nothing it shows can be worked while the lock screen covers it)
// (`ctl` checks its own: reading is allowed)
const LOCKED_CMDS: [&str; 7] = ["open_window", "restart", "edit_close", "usage_series", "connections", "quit", "ctl"];

/// `routedock-ctl` and dashboard commands that only read
const CTL_READ: [&str; 3] = ["status", "profile", "profiles"];

#[derive(Default)]
pub(super) struct LockState {
    /// a lock file is there
    pub enabled: bool,
    /// the settings are open (always, without a lock)
    pub data_open: bool,
    /// the window (and with it the tray) may be worked
    pub ui_open: bool,
    /// the tray alone may be worked (unlocked from its panel: the window still asks)
    pub tray_open: bool,
    /// a settings change is allowed until then (and the admin key is kept until then)
    grace_until: Option<Instant>,
    admin_keys: Option<Keys>,
    /// the opened keys may change settings (the admin lock is off, or they hold the admin key)
    may_change: bool,
    /// the last time a window or the panel was used (idle time where the OS does not tell)
    last_use: Option<Instant>,
    /// each window's commands that wait for a confirmation (one action may be several); one confirmed just now
    /// passes once
    pending: HashMap<u64, Vec<Value>>,
    /// windows that locked over a change that was not made: they get everything as it is once unlocked
    owed: std::collections::HashSet<u64>,
    pass_once: bool,
    policy: Policy,
    admin_separate: bool,
    /// the lock file's policy was changed by hand (put back to the defaults when it opened)
    tampered: bool,
    /// the screen locks and the sleep: the last tick and the last look at the OS session
    last_tick: Option<Instant>,
    next_os_look: Option<Instant>,
    os_locked: bool,
    /// the global settings the lock file keeps for the lock screen (written when they change)
    ui_saved: Map<String, Value>,
    /// a trusted network slot is looked for (off this thread) and when to look again while the data is locked
    net_busy: bool,
    next_net: Option<Instant>,
    /// a way was right and the second step's code is asked: whose, the keys it opened, what then
    otp_wait: Option<OtpWait>,
    /// a TOTP secret shown as a QR code, until its first code turns the second step on
    otp_draft: Option<routedock_core::totp::SecretBytes>,
    /// what a passkey signs to unlock (the window gets it with the state; new after each try)
    challenge: routedock_core::seckey::passkey::Challenge,
    /// the automatic locks are paused until then (Unix seconds; 0 = until turned back on)
    pause: Option<i64>,
}

/// what waits for the second step's code
pub(super) struct OtpWait {
    n: u64,
    keys: Keys,
    /// the lock is being turned off (not opened)
    disable: bool,
    /// asked in the tray's panel: the tray opens, not the window
    tray: bool,
}

impl LockState {
    /// a window went away: its waiting command with it
    pub fn forget(&mut self, n: u64) {
        self.pending.remove(&n);
        self.owed.remove(&n);
        if self.otp_wait.as_ref().is_some_and(|w| w.n == n) {
            self.otp_wait = None;
        }
    }

    fn grace(&self) -> bool {
        self.grace_until.is_some_and(|t| Instant::now() < t)
    }

    /// the automatic locks (start, window, idle, the OS session) are paused now
    fn paused(&self) -> bool {
        self.pause.is_some_and(|until| until == 0 || lock::now() < until)
    }
}

impl Controller {
    pub(super) fn lock_dir(&self) -> PathBuf {
        self.config_path.parent().map(Path::to_path_buf).unwrap_or_default()
    }

    /// the lock is on and the screens are not skipped (debug builds: ROUTEDOCK_LOCK=off)
    fn lock_screens(&self) -> bool {
        self.lock.enabled && !lock::dev_skip_screens()
    }

    /// the window is locked now
    pub(super) fn ui_locked(&self) -> bool {
        self.lock_screens() && !(self.lock.data_open && self.lock.ui_open)
    }

    /// the tray (its panel, menu and hotkeys) is locked now: open with the window, or by itself
    pub(super) fn tray_locked(&self) -> bool {
        self.lock_screens() && !(self.lock.data_open && (self.lock.ui_open || self.lock.tray_open))
    }

    /// the client is the tray's status panel (or routedock-ctl, which sends no lock commands)
    fn is_panel(&self, n: u64) -> bool {
        self.clients.get(&n).is_some_and(|c| c.panel)
    }

    /// At start, before the settings are read: whether they are locked, and the ways that open them without the
    /// user (debug builds: ROUTEDOCK_DEV_UNLOCK; the OS account when the policy says so). Returns false while the
    /// settings stay locked.
    pub(super) fn lock_start(&mut self) -> bool {
        let dir = self.lock_dir();
        self.lock.enabled = lock::enabled_in(&dir);
        if !self.lock.enabled {
            lock::set_open(None);
            self.lock.data_open = true;
            self.lock.ui_open = true;
            return true;
        }
        lock::harden_memory();
        let vault = match Vault::load(&dir) {
            Ok(v) => v,
            Err(e) => {
                self.app_log(Level::Warn, &tr("Could not read the app lock: {e}").replace("{e}", &e));
                return false;
            }
        };
        self.lock.policy = vault.policy.clone();
        self.lock.admin_separate = vault.admin_separate;
        self.lock.ui_saved = vault.ui.clone();
        // a pause from before the app restarted (on this boot): open, as it was
        if let Some((keys, until)) = lock::load_pause(&dir, &vault) {
            self.lock.pause = Some(until);
            self.lock_opened(keys, &vault, false);
            self.lock.ui_open = true;
            self.lock.last_use = Some(Instant::now());
            self.app_log(Level::Info, &tr("Automatic locks are paused: RouteDock opened without asking"));
            return true;
        }
        if lock::is_open() {
            self.lock.data_open = true;
            return true;
        }
        // (not in a release build at all: tools/check_release_bypass.py looks for these names)
        #[cfg(debug_assertions)]
        if let Some(pw) = lock::dev_unlock_password()
            && let Ok(keys) = vault.open(&Secret::of("password", &pw).expect("a kind"))
        {
            self.app_log(Level::Warn, "ROUTEDOCK_DEV_UNLOCK: the settings were opened without asking (debug build)");
            self.lock_opened(keys, &vault, false);
            return true;
        }
        if vault.policy.autostart == "os"
            && vault.has(Kind::Os)
            && let Ok(keys) = vault.open(&Secret::Os)
        {
            // (the data only: the window still asks)
            self.lock_opened(keys, &vault, false);
            return true;
        }
        false
    }

    /// The settings while they are locked: defaults with the lock file's language and look, no cards.
    pub(super) fn load_locked(&mut self) {
        let mut g = Map::new();
        for (k, v) in &self.lock.ui_saved {
            if lock::UI_KEYS.contains(&k.as_str()) {
                g.insert(k.clone(), v.clone());
            }
        }
        self.glob = config::validate_global(&Value::Object(g));
        self.prefabs = Default::default();
        routedock_core::i18n::apply(&json!({"language": self.glob["language"], "tech_terms": self.glob["tech_terms"]}));
        self.graph = graph::validate(&json!({}));
        // (never written over the locked file)
        self.can_save = false;
        self.lock.data_open = false;
        self.lock.ui_open = false;
        self.rebuild();
        *self.shared_glob.locked() = self.glob.clone();
        self.app_log(Level::Info, &tr("RouteDock is locked: unlock it to start the cards"));
    }

    /// keys opened: kept for the data; the admin key only for the grace
    fn lock_opened(&mut self, keys: Keys, vault: &Vault, user: bool) {
        let tampered = !vault.signed_by(&keys);
        self.lock.may_change = vault.may_change(&keys);
        let admin = keys.admin.is_some();
        lock::set_open(Some(Keys { data: keys.data.clone(), admin: None, slot: keys.slot.clone() }));
        self.lock.data_open = true;
        if user {
            self.lock.ui_open = true;
            self.lock.last_use = Some(Instant::now());
            if self.lock.may_change {
                self.lock.admin_keys = admin.then(|| keys.clone());
                self.lock.grace_until =
                    Some(Instant::now() + Duration::from_secs(u64::from(self.lock.policy.grace_minutes) * 60));
            }
        }
        if tampered {
            self.lock_repair(&keys);
        }
    }

    /// the lock file's policy or roles were changed outside RouteDock: the strict defaults again, and a warning
    fn lock_repair(&mut self, keys: &Keys) {
        let dir = self.lock_dir();
        let Ok(mut v) = Vault::load(&dir) else { return };
        v.policy = Policy::default();
        // (a second step's secret there: asked at every unlock)
        if !v.otp.is_empty() {
            v.policy.otp = "unlock".into();
        }
        // (a slot without the admin key means the admin lock was on; a trusted network never has it)
        v.admin_separate =
            v.admin_separate || v.slots.iter().any(|s| !s.is_admin() && !s.kind().is_some_and(Kind::data_only));
        v.sign(keys);
        let _ = v.save(&dir);
        self.lock.policy = v.policy.clone();
        self.lock.admin_separate = v.admin_separate;
        self.lock.may_change = v.may_change(keys);
        self.lock.tampered = true;
        self.app_log(Level::Warn, &tr("The app lock's settings were changed outside RouteDock: they were set back"));
    }

    /// what the window and panel are told about the lock
    pub(super) fn lock_json(&self) -> Value {
        let vault = if self.lock.enabled { Vault::load(&self.lock_dir()).ok() } else { None };
        let slots: Vec<Value> = vault
            .iter()
            .flat_map(|v| v.slots.iter())
            .map(|s| {
                let net = s.rules().map(|r| r.label()).or_else(|| s.binding().map(|b| b.url)).unwrap_or_default();
                json!({"id": s.id, "kind": s.kind, "label": s.label, "admin": s.is_admin(), "created": s.created, "net": net})
            })
            .collect();
        let kinds: Vec<&str> = Kind::ALL
            .into_iter()
            .filter(|k| !k.automatic() && vault.as_ref().is_some_and(|v| v.has(*k)))
            .map(Kind::name)
            .collect();
        let wait = vault.as_ref().map(|v| v.wait_left(lock::now())).unwrap_or(0);
        json!({
            "enabled": self.lock.enabled,
            "locked": self.ui_locked(),
            "tray_locked": self.tray_locked(),
            "data_open": self.lock.data_open,
            "may_change": !self.lock.enabled || self.lock.may_change,
            "grace": self.lock.grace(),
            "paused": self.lock.paused(),
            "pause_until": self.lock.pause.unwrap_or(0),
            "admin_separate": self.lock.admin_separate,
            "kinds": kinds,
            "slots": slots,
            // (the FIDO2 and passkey credentials a key or phone is asked for: their IDs are not secret)
            "fido_creds": vault.as_ref().map(|v| v.fido_creds()).unwrap_or_default(),
            "passkey_creds": vault.as_ref().map(|v| v.creds_of(Kind::Passkey)).unwrap_or_default(),
            "challenge": self.lock.challenge.text(),
            "policy": self.lock.policy,
            "wait": wait,
            "fails": vault.as_ref().map(|v| v.fails).unwrap_or(0),
            "tampered": self.lock.tampered,
            "dev_bypass": lock::DEV_BYPASS_BUILT && self.lock.enabled && lock::dev_skip_screens(),
            "idle_known": routedock_core::presence::idle_seconds().is_some(),
            "os_lock_known": cfg!(not(target_os = "macos")),
            "os_secret": routedock_core::secret::protect("x").is_ok(),
        })
    }

    pub(super) fn lock_broadcast(&mut self) {
        let msg = json!({"ev": "lock", "lock": self.lock_json()});
        self.broadcast(&msg);
        // (the tray's menu and panel follow)
        self.publish_cards();
        self.send_panels();
        self.shortcut_lock_changed();
    }

    /// Lock the window and the tray now (the cards keep running).
    pub(super) fn lock_now(&mut self, why: &str) {
        if !self.lock.enabled || !(self.lock.ui_open || self.lock.tray_open) {
            return;
        }
        self.lock.ui_open = false;
        self.lock.tray_open = false;
        self.lock.grace_until = None;
        self.lock.admin_keys = None;
        let waited: Vec<u64> = self.lock.pending.keys().copied().collect();
        self.lock.otp_wait = None;
        self.lock.otp_draft = None;
        self.file_close();
        self.app_log(Level::Info, &tr("RouteDock locked ({why})").replace("{why}", why));
        self.lock_broadcast();
        for n in waited {
            self.lock_refuse_pending(n);
        }
    }

    /// Pause the automatic locks for `minutes` (0: until turned back on), kept for a restart of the app on this boot.
    fn lock_pause_start(&mut self, v: &Value) {
        let Some(keys) = lock::open_keys() else { return };
        let minutes = v["minutes"].as_i64().unwrap_or(0).clamp(0, lock::PAUSE_MAX_SECS / 60);
        let until = if minutes == 0 { 0 } else { lock::now() + minutes * 60 };
        let kept = lock::save_pause(&self.lock_dir(), &keys, until);
        self.lock.pause = Some(until);
        let what = if until == 0 {
            tr("Automatic locks paused until they are turned back on")
        } else {
            tr("Automatic locks paused until {time}").replace("{time}", &routedock_core::log::local_minute(until))
        };
        self.app_log(Level::Setting, &what);
        if let Err(e) = kept {
            self.app_log(Level::Warn, &tr("The pause ends if RouteDock restarts: {e}").replace("{e}", &e));
        }
        self.lock_broadcast();
    }

    /// The automatic locks back on (by the user, or the pause's time is over).
    fn lock_pause_end(&mut self, why: &str) {
        if self.lock.pause.take().is_none() {
            return;
        }
        lock::clear_pause(&self.lock_dir());
        self.app_log(Level::Info, &tr("Automatic locks back on ({why})").replace("{why}", why));
        self.lock_broadcast();
    }

    /// a window or the panel was used
    pub(super) fn lock_touch(&mut self) {
        self.lock.last_use = Some(Instant::now());
    }

    /// Whether a window's command may run now. A command that changes settings without a confirmation waits for
    /// one (the window is asked); anything but a few harmless ones waits while the window is locked.
    pub(super) fn lock_gate(&mut self, n: u64, cmd: &str, v: &Value) -> bool {
        if !self.lock.enabled || cmd.starts_with("lock_") {
            return true;
        }
        self.lock_touch();
        if std::mem::take(&mut self.lock.pass_once) && !self.ui_locked() {
            return true;
        }
        // (the tray's panel: its switches and picks once the tray is open)
        if self.is_panel(n) {
            if !self.tray_locked() || LOCKED_CMDS.contains(&cmd) || lock::dev_skip_screens() {
                return true;
            }
            self.send_to(n, &json!({"ev": "lock", "lock": self.lock_json()}));
            return false;
        }
        let change = CHANGE_CMDS.contains(&cmd)
            || (cmd.starts_with("web_ui_") && cmd != "web_ui_copy")
            || cmd.starts_with("bypass_") && cmd != "bypass_refresh" && cmd != "bypass_check";
        if self.ui_locked() {
            if LOCKED_CMDS.contains(&cmd) || lock::dev_skip_screens() {
                return true;
            }
            self.send_to(n, &json!({"ev": "lock", "lock": self.lock_json()}));
            // (sent just as it locked)
            if change || matches!(cmd, "move" | "group_collapse") {
                self.lock_refused(n);
            }
            return false;
        }
        if !change || lock::dev_skip_screens() || (self.lock.may_change && self.lock.grace()) {
            return true;
        }
        self.lock.pending.entry(n).or_default().push(v.clone());
        let admin = self.lock.admin_separate && !self.lock.may_change;
        self.send_to(n, &json!({"ev": "lock_confirm", "admin": admin, "lock": self.lock_json()}));
        false
    }

    /// The changes that waited for window `n`'s confirmation will not be made.
    fn lock_refuse_pending(&mut self, n: u64) {
        let Some(waited) = self.lock.pending.remove(&n) else { return };
        if waited.iter().any(|v| v["cmd"] == "file_apply") {
            self.file_close();
        }
        self.lock_refused(n);
    }

    /// A change of window `n` was not made: the window, which may show it already (a deleted block is off its
    /// canvas at once), gets everything as it is (a locked one is shown nothing: once it is unlocked).
    fn lock_refused(&mut self, n: u64) {
        self.send_to(n, &json!({"ev": "lock_refused"}));
        if self.ui_locked() {
            self.lock.owed.insert(n);
        } else {
            self.lock_restore(n);
        }
    }

    fn lock_restore(&mut self, n: u64) {
        let graph = self.graph_json();
        self.send_to(n, &graph);
        let settings = json!({"ev": "settings", "settings": self.settings_json()});
        self.send_to(n, &settings);
    }

    /// whether the tray's own actions (its menu, hotkeys) may run: not while locked
    pub(super) fn lock_allows_tray(&mut self) -> bool {
        if !self.tray_locked() {
            return true;
        }
        self.notify_user(&tr("RouteDock is locked: unlock it in the tray panel or the window"));
        false
    }

    /// `routedock-ctl` and the web dashboard: only reading while locked
    pub(super) fn lock_allows_ctl(&self, args: &[&str]) -> Result<(), String> {
        // (a file opened while locked waits for the window to be unlocked)
        let read = args.first().is_some_and(|a| CTL_READ.contains(a) && args.len() == 1);
        if !self.ui_locked() || read || args.first() == Some(&ctl::OPEN_FILE) {
            return Ok(());
        }
        Err(tr("RouteDock is locked: unlock it in the window first"))
    }

    /// Each second: the idle time, the OS session's lock and sleep (a tick that came much later), the grace.
    pub(super) fn lock_tick(&mut self) {
        let now = Instant::now();
        let slept = self.lock.last_tick.is_some_and(|t| now.duration_since(t) > Duration::from_secs(30));
        self.lock.last_tick = Some(now);
        if !self.lock.enabled {
            return;
        }
        if self.lock.grace_until.is_some() && !self.lock.grace() {
            self.lock.grace_until = None;
            self.lock.admin_keys = None;
        }
        if !self.lock.data_open {
            self.lock_look_for_network();
        }
        if self.lock.pause.is_some() && !self.lock.paused() {
            self.lock_pause_end(&tr("the pause is over"));
        }
        if !(self.lock.ui_open || self.lock.tray_open) || self.lock.paused() {
            return;
        }
        let p = self.lock.policy.clone();
        if p.lock_on_os_lock && slept {
            self.lock_now(&tr("the computer slept"));
            return;
        }
        if p.lock_on_os_lock && self.lock.next_os_look.is_none_or(|t| now >= t) {
            // (Linux asks logind: every few seconds)
            self.lock.next_os_look = Some(now + Duration::from_secs(if cfg!(windows) { 1 } else { 5 }));
            let locked = routedock_core::presence::screen_locked() == Some(true);
            let was = std::mem::replace(&mut self.lock.os_locked, locked);
            if locked && !was {
                self.lock_now(&tr("the session was locked"));
                return;
            }
        }
        if p.idle_minutes > 0 {
            let idle = routedock_core::presence::idle_seconds()
                .unwrap_or_else(|| self.lock.last_use.map(|t| now.duration_since(t).as_secs()).unwrap_or(0));
            if idle >= u64::from(p.idle_minutes) * 60 {
                self.lock_now(&tr("idle for {n} minutes").replace("{n}", &p.idle_minutes.to_string()));
            }
        }
    }

    /// a window opens: locked first when the policy says so (the first window after none; a tray opened by itself
    /// stays open, the window asks anyway)
    pub(super) fn lock_window_opens(&mut self) {
        if self.lock.policy.lock_on_open && self.lock.ui_open && !self.has_window() && !self.lock.paused() {
            self.lock_now(&tr("the window opened"));
        }
    }

    /// the last window closed: locked when the policy locks on opening (so the panel is locked too)
    pub(super) fn lock_window_closed(&mut self) {
        if self.lock.enabled
            && self.lock.policy.lock_on_open
            && self.lock.ui_open
            && !self.has_window()
            && !self.lock.paused()
        {
            self.lock_now(&tr("the window closed"));
        }
    }

    /// the lock file's copy of the look and language, written when it changes (on every save)
    pub(super) fn lock_save_ui(&mut self) {
        if !self.lock.enabled || !self.lock.data_open {
            return;
        }
        let ui: Map<String, Value> =
            lock::UI_KEYS.iter().filter_map(|k| self.glob.get(*k).map(|v| (k.to_string(), v.clone()))).collect();
        if ui == self.lock.ui_saved {
            return;
        }
        let dir = self.lock_dir();
        if let Ok(mut v) = Vault::load(&dir) {
            v.ui = ui.clone();
            if v.save(&dir).is_ok() {
                self.lock.ui_saved = ui;
            }
        }
    }

    /// what a failed try tells the window
    fn lock_error(&mut self, n: u64, e: UnlockError) {
        let (code, wait, left) = match e {
            UnlockError::Wait(s) => ("wait", s, None),
            UnlockError::Wrong { left } => ("wrong", 0, left),
            UnlockError::Wiped => ("wiped", 0, None),
            UnlockError::NoSlot => ("no_slot", 0, None),
            UnlockError::File(m) => {
                self.app_log(Level::Warn, &tr("Could not read the app lock: {e}").replace("{e}", &m));
                ("file", 0, None)
            }
        };
        if code == "wrong" || code == "wait" {
            self.app_log(Level::Warn, &tr("A wrong unlock attempt"));
        }
        self.send_to(
            n,
            &json!({"ev": "lock_error", "code": code, "wait": wait, "left": left, "lock": self.lock_json()}),
        );
    }

    /// what the window sent as a way to unlock; None (and the window told why) when it cannot be used
    fn lock_secret(&mut self, n: u64, kind: &str, text: &str) -> Option<Secret> {
        let mut s = Secret::of(kind, text);
        // (a passkey's signature is checked against the core's own challenge, which is then used up)
        if let Some(sec) = s.as_mut() {
            sec.set_challenge(self.lock.challenge.bytes());
        }
        if kind == "passkey" {
            self.lock.challenge.renew();
        }
        if s.is_none() {
            let code = if kind == "keyfile" { "keyfile_read" } else { "bad_input" };
            self.send_to(
                n,
                &json!({"ev": "lock_error", "code": code, "wait": 0, "left": null, "lock": self.lock_json()}),
            );
        }
        s
    }

    /// The data opened by itself (a trusted network): the settings read and the cards started; the window and the
    /// panel stay locked.
    pub(super) fn lock_opened_alone(&mut self, keys: Keys, vault: &Vault) {
        self.lock_opened(keys, vault, false);
        self.load();
        self.apply_subserve();
        self.apply_webui();
        self.resend_hello();
        self.lock_broadcast();
    }

    /// While the data is locked and a trusted network slot is there: the networks looked at every 15 s (sooner
    /// after a change), off this thread
    fn lock_look_for_network(&mut self) {
        let now = Instant::now();
        if self.lock.net_busy || self.lock.next_net.is_some_and(|t| now < t) {
            return;
        }
        self.lock.next_net = Some(now + Duration::from_secs(15));
        let Ok(vault) = Vault::load(&self.lock_dir()) else { return };
        let bindings = vault.tang_bindings();
        if !vault.has(Kind::Network) && bindings.is_empty() {
            return;
        }
        self.lock.net_busy = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let facts = routedock_core::trustnet::current();
            // (each company key server asked in turn; one that answers is enough)
            let tang = bindings
                .into_iter()
                .find_map(|(id, b)| routedock_core::tang::recover(&b).ok().map(|key| (id, b.url, key)));
            let _ = tx.send(super::Msg::Work(Box::new(move |c: &mut Controller| c.lock_network_seen(facts, tang))));
        });
    }

    fn lock_network_seen(
        &mut self,
        facts: routedock_core::trustnet::Facts,
        tang: Option<(String, String, routedock_core::seckey::Zeroizing<Vec<u8>>)>,
    ) {
        self.lock.net_busy = false;
        if !self.lock.enabled || self.lock.data_open {
            return;
        }
        let Ok(vault) = Vault::load(&self.lock_dir()) else { return };
        if let Some((id, url, key)) = tang
            && let Ok(keys) = vault.open_tang(&id, key)
        {
            self.app_log(
                Level::Info,
                &tr("Opened by the company key server ({url}): the cards start, the window stays locked")
                    .replace("{url}", &url),
            );
            self.lock_opened_alone(keys, &vault);
            return;
        }
        if let Ok(keys) = vault.open_network(&facts) {
            let label = vault.slots.iter().find(|s| s.id == keys.slot).and_then(|s| s.rules()).map(|r| r.label());
            self.app_log(
                Level::Info,
                &tr("Opened on a trusted network ({net}): the cards start, the window stays locked")
                    .replace("{net}", &label.unwrap_or_default()),
            );
            self.lock_opened_alone(keys, &vault);
        }
    }

    /// the files the wipe removes (the settings and the profiles; the lock file is removed by the lock)
    fn wipe_paths(&self) -> Vec<PathBuf> {
        let c = &self.config_path;
        vec![
            c.clone(),
            c.with_file_name("config.json.tmp"),
            c.with_file_name("config.v2.json"),
            PathBuf::from(format!("{}.broken", c.display())),
            routedock_core::profiles::dir_of(c),
            routedock_core::prefabs::path_of(c),
        ]
    }

    /// The `lock_*` commands of the window.
    pub(super) fn lock_command(&mut self, n: u64, cmd: &str, v: &Value) {
        let dir = self.lock_dir();
        let kind = v["kind"].as_str().unwrap_or("");
        let text = v["text"].as_str().unwrap_or("");
        let panel = self.is_panel(n);
        // (the tray's panel only unlocks the tray, or locks)
        if panel && !matches!(cmd, "lock_state" | "lock_unlock" | "lock_otp" | "lock_cancel" | "lock_now") {
            return;
        }
        match cmd {
            // the networks now, for the trusted network form (the conditions it starts from)
            "lock_net_look" => {
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let facts = routedock_core::trustnet::current();
                    let suggest = routedock_core::trustnet::Rules::suggest(&facts);
                    let _ = tx.send(super::Msg::Work(Box::new(move |c: &mut Controller| {
                        c.send_to(n, &json!({"ev": "lock_net", "facts": facts, "suggest": suggest}));
                    })));
                });
            }
            "lock_state" => self.send_to(n, &json!({"ev": "lock", "lock": self.lock_json()})),
            "lock_now" => {
                // (locking by hand ends a pause)
                self.lock_pause_end(&tr("locked by the user"));
                self.lock_now(&tr("by the user"));
            }
            "lock_resume" => self.lock_pause_end(&tr("turned back on by the user")),
            "lock_cancel" => {
                if self.lock.otp_wait.as_ref().is_some_and(|w| w.n == n) {
                    self.lock.otp_wait = None;
                }
                self.lock_refuse_pending(n);
            }
            // the second step's code
            "lock_otp" => {
                let Some(wait) = self.lock.otp_wait.take_if(|w| w.n == n) else { return };
                let paths = self.wipe_paths();
                let r = lock::otp_attempt(&dir, &wait.keys, text, lock::now(), || {
                    for p in &paths {
                        let _ = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
                    }
                });
                match r {
                    Ok(()) if wait.disable => self.lock_turn_off(n, wait.keys),
                    Ok(()) if wait.tray => self.lock_tray_unlocked(n, wait.keys),
                    Ok(()) => self.lock_unlocked(n, wait.keys),
                    Err(UnlockError::Wiped) => self.lock_wiped(n),
                    Err(UnlockError::NoSlot) => {
                        let msg = json!({"ev": "lock_error", "code": "otp_missing", "wait": 0, "left": null, "lock": self.lock_json()});
                        self.send_to(n, &msg);
                    }
                    Err(e) => {
                        self.lock.otp_wait = Some(wait);
                        self.lock_error(n, e);
                        self.send_to(n, &json!({"ev": "lock_otp", "lock": self.lock_json()}));
                    }
                }
            }
            // a new TOTP secret for the authenticator app (on once its first code is right)
            "lock_otp_new" => {
                if !self.lock.enabled || self.ui_locked() || !self.lock.may_change {
                    return;
                }
                let secret = routedock_core::totp::new_secret();
                let account = std::env::var("COMPUTERNAME")
                    .or_else(|_| std::env::var("HOSTNAME"))
                    .unwrap_or_else(|_| "RouteDock".into());
                let uri = routedock_core::totp::uri(&secret, &account);
                let text = routedock_core::totp::base32(&secret);
                self.lock.otp_draft = Some(secret);
                self.send_to(n, &json!({"ev": "lock_otp_new", "uri": uri, "secret": text}));
            }
            // a way given on the lock screen or to confirm a change
            "lock_unlock" => {
                if !self.lock.enabled {
                    return;
                }
                let Some(secret) = self.lock_secret(n, kind, text) else { return };
                let paths = self.wipe_paths();
                let r = lock::attempt(&dir, &secret, lock::now(), || {
                    for p in &paths {
                        let _ = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
                    }
                });
                match r {
                    Ok(keys) => {
                        // (unlocked with the window open: a change being confirmed; the panel only opens)
                        let change = !panel && !self.ui_locked();
                        if Vault::load(&dir).is_ok_and(|v| v.otp_needed(&keys, change)) {
                            self.lock.otp_wait = Some(OtpWait { n, keys, disable: false, tray: panel });
                            self.send_to(n, &json!({"ev": "lock_otp", "lock": self.lock_json()}));
                        } else if panel {
                            self.lock_tray_unlocked(n, keys);
                        } else {
                            self.lock_unlocked(n, keys);
                        }
                    }
                    Err(UnlockError::Wiped) => self.lock_wiped(n),
                    Err(e) => self.lock_error(n, e),
                }
            }
            // turn the lock on: the first way, the recovery phrase's length, the policy
            "lock_setup" => {
                lock::harden_memory();
                if self.lock.enabled {
                    return;
                }
                let Some(secret) = self.lock_secret(n, kind, text) else { return };
                let words = v["words"].as_u64().unwrap_or(12) as u32;
                let policy: Policy = serde_json::from_value(v["policy"].clone()).unwrap_or_default();
                let (mut vault, keys, phrase) = match Vault::create(&secret, words, policy) {
                    Ok(x) => x,
                    Err(e) => {
                        self.send_to(
                            n,
                            &json!({"ev": "lock_error", "code": e, "wait": 0, "left": null, "lock": self.lock_json()}),
                        );
                        return;
                    }
                };
                vault.ui = lock::UI_KEYS
                    .iter()
                    .filter_map(|k| self.glob.get(*k).map(|v| (k.to_string(), v.clone())))
                    .collect();
                if let Err(e) = vault.save(&dir) {
                    self.send_to(n, &json!({"ev": "error", "message": e}));
                    return;
                }
                lock::set_open(Some(keys.clone()));
                if let Err(e) = config::save_to(&self.config_path, &self.glob, &self.graph) {
                    // (back as it was)
                    lock::set_open(None);
                    let _ = std::fs::remove_file(lock::path_in(&dir));
                    self.send_to(n, &json!({"ev": "error", "message": format!("{e:?}")}));
                    return;
                }
                let failed = routedock_core::profiles::rewrite_all(
                    &routedock_core::profiles::dir_of(&self.config_path),
                    None,
                    Some(&keys),
                ) + routedock_core::prefabs::rewrite(
                    &routedock_core::prefabs::path_of(&self.config_path),
                    None,
                    Some(&keys),
                ) + routedock_core::tls::rewrite_keys(&self.data_dir().join("certs"), None, Some(&keys));
                if failed > 0 {
                    self.app_log(
                        Level::Warn,
                        &tr("{n} profiles or key files could not be encrypted").replace("{n}", &failed.to_string()),
                    );
                }
                self.lock.enabled = true;
                self.lock.policy = vault.policy.clone();
                self.lock.admin_separate = false;
                self.lock.ui_saved = vault.ui.clone();
                self.lock_opened(keys, &vault, true);
                self.app_log(Level::Setting, &tr("App lock turned on"));
                self.send_to(n, &json!({"ev": "lock_phrase", "phrase": phrase.as_str(), "first": true}));
                self.lock_broadcast();
            }
            // turn it off: an admin's way given again right now
            "lock_disable" => {
                if !self.lock.enabled {
                    return;
                }
                let Some(secret) = self.lock_secret(n, kind, text) else { return };
                let vault = match Vault::load(&dir) {
                    Ok(v) => v,
                    Err(e) => return self.lock_error(n, UnlockError::File(e)),
                };
                let keys = match vault.open(&secret) {
                    Ok(k) if vault.may_change(&k) => k,
                    Ok(_) => {
                        self.send_to(n, &json!({"ev": "lock_error", "code": "admin_needed", "wait": 0, "left": null, "lock": self.lock_json()}));
                        return;
                    }
                    Err(e) => return self.lock_error(n, e),
                };
                if vault.otp_needed(&keys, true) {
                    self.lock.otp_wait = Some(OtpWait { n, keys, disable: true, tray: false });
                    self.send_to(n, &json!({"ev": "lock_otp", "lock": self.lock_json()}));
                    return;
                }
                self.lock_turn_off(n, keys);
            }
            "lock_add" | "lock_remove" | "lock_rename" | "lock_renew" | "lock_policy" | "lock_admin"
            | "lock_otp_on" | "lock_otp_off" | "lock_pause" | "lock_order" => self.lock_change(n, cmd, v),
            _ => {}
        }
    }

    /// The way (and code) given was right: open, then run what waited for it.
    fn lock_unlocked(&mut self, n: u64, keys: Keys) {
        let Ok(vault) = Vault::load(&self.lock_dir()) else { return };
        let was_open = self.lock.data_open;
        self.lock_opened(keys, &vault, true);
        self.app_log(Level::Info, &tr("RouteDock unlocked"));
        if !was_open {
            // the settings for the first time: read, the cards start, the windows start over
            self.load();
            self.apply_subserve();
            self.apply_webui();
            self.resend_hello();
        }
        self.lock_broadcast();
        for n in std::mem::take(&mut self.lock.owed) {
            self.lock_restore(n);
        }
        self.file_waiting(n);
        if let Some(p) = self.lock.pending.remove(&n) {
            if self.lock.may_change {
                for v in &p {
                    self.lock.pass_once = true;
                    self.on_command(n, v);
                    self.lock.pass_once = false;
                }
            } else {
                self.send_to(n, &json!({"ev": "lock_confirm", "admin": true, "lock": self.lock_json()}));
                // (why it is asked again)
                let msg = json!({"ev": "lock_error", "code": "admin_needed", "wait": 0, "left": null, "lock": self.lock_json()});
                self.send_to(n, &msg);
                self.lock.pending.insert(n, p);
            }
        }
    }

    /// The way (and code) given in the tray's panel was right: the tray opens (no grace, no admin key: the panel
    /// changes no settings), the window still asks. In the window that asks for a desktop shortcut: its action only.
    fn lock_tray_unlocked(&mut self, n: u64, keys: Keys) {
        if self.clients.get(&n).is_some_and(|c| c.ask) {
            return self.shortcut_unlocked(keys);
        }
        let Ok(vault) = Vault::load(&self.lock_dir()) else { return };
        let was_open = self.lock.data_open;
        self.lock_opened(keys, &vault, false);
        self.lock.tray_open = true;
        self.lock.last_use = Some(Instant::now());
        self.app_log(Level::Info, &tr("The tray was unlocked (the window stays locked)"));
        if !was_open {
            self.load();
            self.apply_subserve();
            self.apply_webui();
            self.resend_hello();
        }
        self.lock_broadcast();
    }

    /// too many wrong tries: the settings are gone, RouteDock starts over without a lock
    fn lock_wiped(&mut self, n: u64) {
        self.app_log(Level::Warn, &tr("Too many wrong attempts: the settings were wiped"));
        lock::set_open(None);
        lock::clear_pause(&self.lock_dir());
        self.lock = LockState::default();
        self.shortcut = None;
        self.load();
        self.resend_hello();
        self.lock_broadcast();
        self.send_to(
            n,
            &json!({"ev": "lock_error", "code": "wiped", "wait": 0, "left": null, "lock": self.lock_json()}),
        );
    }

    /// The lock off (the admin's way given): every file plain again, the lock file gone.
    fn lock_turn_off(&mut self, n: u64, keys: Keys) {
        let dir = self.lock_dir();
        let Ok(vault) = Vault::load(&dir) else { return };
        let failed = routedock_core::profiles::rewrite_all(
            &routedock_core::profiles::dir_of(&self.config_path),
            Some(&keys),
            None,
        ) + routedock_core::prefabs::rewrite(
            &routedock_core::prefabs::path_of(&self.config_path),
            Some(&keys),
            None,
        ) + routedock_core::tls::rewrite_keys(&self.data_dir().join("certs"), Some(&keys), None);
        lock::set_open(None);
        // (plain over the locked file: on purpose here)
        let written =
            config::save_text(&self.glob, &self.graph).and_then(|text| config::write_text(&self.config_path, &text));
        if let Err(e) = written {
            lock::set_open(Some(keys));
            self.send_to(n, &json!({"ev": "error", "message": format!("{e:?}")}));
            return;
        }
        let _ = std::fs::remove_file(lock::path_in(&dir));
        lock::clear_pause(&dir);
        if vault.has(Kind::Hello) {
            routedock_core::hello::forget();
        }
        if failed > 0 {
            self.app_log(
                Level::Warn,
                &tr("{n} profiles or key files could not be decrypted").replace("{n}", &failed.to_string()),
            );
        }
        self.lock = LockState { enabled: false, data_open: true, ui_open: true, ..Default::default() };
        self.app_log(Level::Setting, &tr("App lock turned off"));
        self.lock_broadcast();
    }

    /// Changes to the lock itself: they need a confirmation like any other setting (the admin's, with the admin
    /// lock on), and the admin key for what only the admin may do.
    fn lock_change(&mut self, n: u64, cmd: &str, v: &Value) {
        if !self.lock.enabled || self.ui_locked() {
            return;
        }
        let confirmed = std::mem::take(&mut self.lock.pass_once) && self.lock.may_change;
        if !confirmed && !(self.lock.may_change && self.lock.grace()) {
            self.lock.pending.entry(n).or_default().push(v.clone());
            let admin = self.lock.admin_separate && !self.lock.may_change;
            self.send_to(n, &json!({"ev": "lock_confirm", "admin": admin, "lock": self.lock_json()}));
            return;
        }
        // (a pause asks like a settings change, but changes nothing in the lock file)
        if cmd == "lock_pause" {
            self.lock_pause_start(v);
            return;
        }
        let dir = self.lock_dir();
        let Ok(mut vault) = Vault::load(&dir) else { return };
        // the keys for this change: the admin's while the grace lasts, else the data key alone
        let keys = match (self.lock.admin_keys.clone(), lock::open_keys()) {
            (Some(a), _) => a,
            (None, Some(k)) => k,
            (None, None) => return,
        };
        let r: Result<Option<String>, String> = match cmd {
            "lock_add" => {
                let kind = v["kind"].as_str().unwrap_or("");
                let text = v["text"].as_str().unwrap_or("");
                // a new key file is made first (at the path the window's save dialog gave)
                let made = if kind == "keyfile" && v["make"] == json!(true) {
                    lock::new_keyfile(Path::new(text)).map_err(|_| "keyfile_write".to_string())
                } else {
                    Ok(())
                };
                made.and_then(|_| {
                    Secret::of(kind, text)
                        .ok_or_else(|| (if kind == "keyfile" { "keyfile_read" } else { "bad_input" }).to_string())
                })
                .and_then(|s| {
                    vault.add(&keys, &s, v["label"].as_str().unwrap_or(""), v["admin"] != json!(false)).map(|_| None)
                })
            }
            "lock_remove" => {
                let had_hello = vault.has(Kind::Hello);
                vault.remove(&keys, v["id"].as_str().unwrap_or("")).map(|_| {
                    // (the Hello way gone: its Hello key too)
                    if had_hello && !vault.has(Kind::Hello) {
                        routedock_core::hello::forget();
                    }
                    None
                })
            }
            "lock_rename" => {
                vault.rename(&keys, v["id"].as_str().unwrap_or(""), v["label"].as_str().unwrap_or("")).map(|_| None)
            }
            "lock_order" => {
                let ids: Vec<String> =
                    v["ids"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
                vault.reorder(&keys, &ids);
                Ok(None)
            }
            "lock_renew" => {
                vault.renew_recovery(&keys, v["words"].as_u64().unwrap_or(12) as u32).map(|p| Some(p.to_string()))
            }
            "lock_policy" => match serde_json::from_value::<Policy>(v["policy"].clone()) {
                Ok(p) if p.autostart == "os" && !vault.has(Kind::Os) => Err("os_slot_needed".into()),
                Ok(p) => {
                    let mut p = p.clean();
                    // (the second step goes on and off with its own commands; here only when it is asked)
                    if vault.otp.is_empty() {
                        p.otp.clear();
                    } else if p.otp.is_empty() {
                        p.otp = vault.policy.otp.clone();
                    }
                    vault.policy = p;
                    vault.sign(&keys);
                    Ok(None)
                }
                Err(e) => Err(e.to_string()),
            },
            "lock_otp_on" => {
                let at = lock::now();
                let code = v["code"].as_str().unwrap_or("");
                match self.lock.otp_draft.clone() {
                    Some(sec) => match routedock_core::totp::verify(&sec, code, at, 0) {
                        Some(step) => {
                            vault.set_otp(&keys, Some(&sec), v["when"].as_str().unwrap_or("unlock"));
                            // (the code just typed is used)
                            vault.otp_last = step;
                            self.lock.otp_draft = None;
                            Ok(None)
                        }
                        None => Err("otp_wrong".into()),
                    },
                    None => Err("otp_missing".into()),
                }
            }
            "lock_otp_off" => {
                vault.set_otp(&keys, None, "");
                Ok(None)
            }
            _ => {
                let on = v["on"] == json!(true);
                let mut admins: Vec<String> =
                    v["admins"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
                // on with the admin's new password: that way is the admin's, the ones there were are the users'
                let text = v["text"].as_str().unwrap_or("");
                let added = if on && !text.is_empty() && keys.admin.is_some() {
                    match Secret::of(v["kind"].as_str().unwrap_or("password"), text) {
                        Some(sec) => vault.add(&keys, &sec, "", true).map(Some),
                        None => Err("no such kind".into()),
                    }
                } else if on && keys.admin.is_none() {
                    Err("admin_needed".into())
                } else {
                    Ok(None)
                };
                added.and_then(|id| {
                    admins.extend(id);
                    vault.set_admin_separate(&keys, on, &admins).map(|_| None)
                })
            }
        };
        match r {
            Ok(phrase) => {
                if let Err(e) = vault.save(&dir) {
                    self.send_to(n, &json!({"ev": "error", "message": e}));
                    return;
                }
                self.lock.policy = vault.policy.clone();
                // (a shorter grace counts at once)
                let grace_end = Instant::now() + Duration::from_secs(u64::from(vault.policy.grace_minutes) * 60);
                if self.lock.grace_until.is_some_and(|t| grace_end < t) {
                    self.lock.grace_until = Some(grace_end);
                }
                self.lock.admin_separate = vault.admin_separate;
                self.lock.may_change = vault.may_change(&keys);
                self.lock.tampered = false;
                let what = match cmd {
                    "lock_add" => tr("A way to unlock was added"),
                    "lock_remove" => tr("A way to unlock was removed"),
                    "lock_rename" => tr("A way to unlock was renamed"),
                    "lock_order" => tr("The order of the ways to unlock was changed"),
                    "lock_renew" => tr("A new recovery phrase was made (the old one no longer works)"),
                    "lock_policy" => tr("App lock settings saved"),
                    "lock_otp_on" => tr("Two-step code turned on"),
                    "lock_otp_off" => tr("Two-step code turned off"),
                    _ => tr(if vault.admin_separate { "Admin lock turned on" } else { "Admin lock turned off" }),
                };
                self.app_log(Level::Setting, &what);
                if let Some(p) = phrase {
                    self.send_to(n, &json!({"ev": "lock_phrase", "phrase": p, "first": false}));
                }
                self.lock_broadcast();
            }
            Err(code) => {
                self.send_to(
                    n,
                    &json!({"ev": "lock_error", "code": code, "wait": 0, "left": null, "lock": self.lock_json()}),
                );
            }
        }
    }
}
