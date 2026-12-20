//! The window's side of the app lock (proxydock-ui only; `#[path]` from the bin): the lock screen, the confirmation
//! of changes, the recovery phrase shown once, Settings > App lock and security, all from the core's "lock" event.

use super::*;

/// a window with the lock's screens: the main window, or the tray's panel (which opens only the tray)
pub trait LockHost: slint::ComponentHandle + 'static {
    /// the tray's panel: the tray's own state, its way offered first
    const TRAY: bool = false;
    fn lock(&self) -> AppLock<'_>;
}

impl LockHost for App {
    fn lock(&self) -> AppLock<'_> {
        self.global::<AppLock>()
    }
}

impl LockHost for Panel {
    const TRAY: bool = true;
    fn lock(&self) -> AppLock<'_> {
        self.global::<AppLock>()
    }
}

/// idle minutes, grace minutes and failures offered (the core keeps any value in range)
const IDLE: [u32; 5] = [0, 5, 10, 15, 30];
const GRACE: [u32; 5] = [0, 1, 5, 15, 30];
const WIPE: [u32; 4] = [0, 5, 10, 20];
const WORDS: [u32; 3] = [12, 18, 24];
/// the pause's chips (minutes): the chosen ones add up (all of them: under the 30 days the core allows)
const PAUSE_MINUTES: [i64; 11] = [5, 15, 30, 60, 180, 360, 720, 1440, 2880, 10080, 20160];

thread_local! {
    /// the recovery phrase being shown (its words) and the two asked back (indexes)
    static PHRASE: std::cell::RefCell<(Vec<String>, usize, usize)> = const { std::cell::RefCell::new((Vec::new(), 0, 0)) };
    /// counts the wait before the next try down on the lock screen
    static WAIT_TIMER: slint::Timer = slint::Timer::default();
    /// the ways the tray may offer first, as the settings list them (after "the first in the list")
    static TRAY_IDS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    /// the lock as the core last told it
    static STATE: std::cell::RefCell<Value> = const { std::cell::RefCell::new(Value::Null) };
    /// Windows Hello, Touch ID or a fingerprint is set up here (asked once, off the UI thread)
    static HELLO_OK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// FIDO2 security keys can be asked here (Windows' WebAuthn is new enough)
    static FIDO_OK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// the pause's chips that are on (1 hour at first)
    static PAUSE_ON: std::cell::RefCell<[bool; 11]> =
        const { std::cell::RefCell::new([false, false, false, true, false, false, false, false, false, false, false]) };
}

/// a chip's words: "15 min", "3 h", "2 d", "1 wk"
fn chip_text(min: i64) -> String {
    let (n, unit) = match min {
        m if m < 60 => (m, "{n} min"),
        m if m < 1440 => (m / 60, "{n} h"),
        m if m < 10080 => (m / 1440, "{n} d"),
        m => (m / 10080, "{n} wk"),
    };
    tr(unit).replace("{n}", &n.to_string())
}

/// the minutes the chosen chips add up to (at most the 30 days the core allows)
fn pause_minutes() -> i64 {
    let on = PAUSE_ON.with(|p| *p.borrow());
    let sum: i64 = PAUSE_MINUTES.iter().zip(on).filter(|(_, on)| *on).map(|(m, _)| m).sum();
    sum.min(proxydock_core::lock::PAUSE_MAX_SECS / 60)
}

/// the chips and the total under them (its end from now)
fn pause_show<H: LockHost>(app: &H) {
    let l = app.lock();
    let on = PAUSE_ON.with(|p| *p.borrow());
    l.set_pause_checks(ModelRc::new(VecModel::from(on.to_vec())));
    let min = pause_minutes();
    l.set_pause_any(min > 0);
    l.set_pause_total(if min == 0 {
        tr("Choose one or more lengths of time: they add up").into()
    } else {
        let end = proxydock_core::lock::now() + min * 60;
        tr("{time} in all · until {end}")
            .replace("{time}", &proxydock_core::util::duration_text(min as u64 * 60))
            .replace("{end}", &proxydock_core::log::local_minute(end))
            .into()
    });
}

pub fn kind_title(kind: &str) -> String {
    tr(match kind {
        "password" => "Password",
        "pin" => "PIN",
        "recovery" => "Recovery phrase",
        "keyfile" => "Key file",
        "hello" => proxydock_core::hello::name(),
        "fido2" => "Security key (FIDO2)",
        "yubikey" => "YubiKey (challenge-response)",
        "passkey" => "Phone passkey (this PC)",
        "network" => "Trusted network",
        "tang" => "Company key server (Tang)",
        _ => "This OS account",
    })
}

/// the kinds the Add a way list offers (Windows Hello where it is set up), by name and as shown
fn add_kinds<H: LockHost>(app: &H) {
    let mut names = vec!["password", "pin", "os", "keyfile"];
    if HELLO_OK.with(|h| h.get()) {
        names.push("hello");
    }
    if FIDO_OK.with(|h| h.get()) {
        names.push("fido2");
        names.push("passkey");
    }
    if proxydock_core::seckey::yubikey::available() {
        names.push("yubikey");
    }
    names.push("network");
    names.push("tang");
    let titles: Vec<String> =
        names.iter().map(|k| if *k == "pin" { tr("PIN (6-12 digits)") } else { kind_title(k) }).collect();
    let l = app.lock();
    l.set_add_kinds(strings(&titles));
    l.set_add_kind_names(strings(&names.iter().map(|s| s.to_string()).collect::<Vec<_>>()));
}

fn strings(v: &[String]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(v.iter().map(|s| SharedString::from(s.as_str())).collect::<Vec<_>>()))
}

/// "YYYY-MM-DD" of a unix time, on this PC's clock (the day a way was added)
fn date_of(ts: i64) -> String {
    // (the local date: "YYYY-MM-DD HH:MM" without the time)
    let mut d = proxydock_core::log::local_minute(ts);
    d.truncate(10);
    d
}

fn minutes(n: u32) -> String {
    if n == 1 { tr("1 minute") } else { tr("{n} minutes").replace("{n}", &n.to_string()) }
}

/// A password's rough strength: the pool of characters it draws from times its length (bits), with a word for it.
pub fn strength(pw: &str) -> String {
    if pw.is_empty() {
        return String::new();
    }
    let has = |f: fn(char) -> bool| pw.chars().any(f);
    let mut pool: f64 = 0.0;
    if has(|c| c.is_ascii_lowercase()) {
        pool += 26.0;
    }
    if has(|c| c.is_ascii_uppercase()) {
        pool += 26.0;
    }
    if has(|c| c.is_ascii_digit()) {
        pool += 10.0;
    }
    if has(|c| c.is_ascii_punctuation() || c == ' ') {
        pool += 33.0;
    }
    if has(|c| !c.is_ascii()) {
        pool += 100.0;
    }
    // (repeated characters count once)
    let mut distinct: Vec<char> = pw.chars().collect();
    distinct.sort_unstable();
    distinct.dedup();
    let len = (pw.chars().count() as f64).min(distinct.len() as f64 * 2.0);
    let bits = len * f64::log2(pool.max(2.0));
    let word = if pw.chars().count() < proxydock_core::lock::MIN_PASSWORD {
        tr("too short")
    } else if bits < 40.0 {
        tr("weak")
    } else if bits < 64.0 {
        tr("fair")
    } else {
        tr("strong")
    };
    tr("Strength: {word}").replace("{word}", &word)
}

/// a refusal's words
/// a text with the system's own approval in it: Windows Hello, Touch ID or the fingerprint
fn with_hello(text: &str) -> String {
    tr(text).replace("{name}", &tr(proxydock_core::hello::name()))
}

pub fn error_text(code: &str, wait: i64, left: Option<u64>) -> String {
    match code {
        "wrong" => match left {
            Some(n) => tr("Wrong. {n} more wrong attempts wipe the settings").replace("{n}", &n.to_string()),
            None => tr("Wrong. Try again"),
        },
        "wait" => tr("Too many wrong attempts: wait {n} seconds").replace("{n}", &wait.to_string()),
        "wiped" => tr("Too many wrong attempts: the settings were wiped"),
        "no_slot" => tr("That way is not set up"),
        "password_short" => tr("A password needs at least 8 characters"),
        "pin_digits" => tr("A PIN is 6 to 12 digits"),
        "admin_needed" => tr("Only the admin can do this: confirm with the admin's way"),
        "recovery_kept" => tr("The recovery phrase cannot be removed, only made again"),
        "last_way" => tr("Keep at least one password or PIN"),
        "last_admin_way" => tr("Keep at least one way for the admin besides the recovery phrase"),
        "no_user_way" => tr("Add a way for the users first: the admin lock leaves them without one"),
        "os_slot_needed" => tr("Add \"This OS account\" as a way to unlock first"),
        "mismatch" => tr("The two entries are not the same"),
        "phrase_wrong" => tr("Those words do not match the phrase"),
        "file" => tr("The lock file could not be read"),
        "keyfile_read" => tr("The key file could not be read"),
        "keyfile_write" => tr("The key file could not be saved there"),
        "keyfile_small" => tr("That file is too small to be a key file (16 bytes at least)"),
        "hello_unavailable" => with_hello("{name} is not set up on this PC"),
        "hello_cancelled" => with_hello("{name} was cancelled"),
        "hello_failed" => with_hello("{name} did not work"),
        "already unlocks with Windows Hello" => with_hello("{name} is already a way to unlock"),
        "key_unavailable" => tr("Security keys cannot be used on this system yet"),
        "key_missing" => tr("No key answered: plug it in (a YubiKey needs slot 2 set to HMAC-SHA1 challenge-response)"),
        "key_cancelled" => tr("The security key was cancelled"),
        "key_timeout" => tr("The key was not touched in time"),
        "key_failed" => tr("The security key did not work"),
        "key_added" => tr("That key is already a way to unlock"),
        "tang_unreachable" => tr("The key server did not answer"),
        "tang_bad" => tr("That is not a Tang key server, or its answer is damaged"),
        "tang_untrusted" => tr("The server's signing key does not have that thumbprint"),
        "tang_url" => tr("Type the server's address, like http://tang.corp.example:7500"),
        "already unlocks with that key server" => tr("That key server is already a way to unlock"),
        "key_no_secret" => tr(
            "This key or phone cannot give the secret the lock needs (hmac-secret / PRF). A phone can be added as \"Phone passkey (this PC)\" instead",
        ),
        "net_empty" => tr("Give at least one condition"),
        "net_mac" => tr("That is not a MAC address (like 00:11:22:33:44:55)"),
        "net_range" => tr("That is not an IP range (like 192.168.0.0/24)"),
        "bad_input" => tr("That cannot be used"),
        "otp_wrong" => tr("That code is not right: check the phone's clock and try the next one"),
        "otp_missing" => tr("The two-step code cannot be checked: open with the recovery phrase"),
        other => other.to_string(),
    }
}

pub fn labels<H: LockHost>(app: &H) {
    let l = app.lock();
    let t = |s: &str| SharedString::from(tr(s));
    l.set_t_cat(t("App lock and security"));
    l.set_t_locked(t("ProxyDock is locked"));
    l.set_t_locked_desc(t("The proxies keep running. Unlock to see and change them"));
    l.set_t_unlock(t("Unlock"));
    l.set_t_confirm(t("Confirm the change"));
    l.set_t_confirm_desc(t("Settings are changed only after the lock is confirmed"));
    l.set_t_confirm_admin(t("Only the admin can change settings: confirm with the admin's way"));
    l.set_t_cancel(t("Cancel"));
    #[cfg(debug_assertions)]
    l.set_t_dev_banner(t("Debug build: the app lock is skipped (PROXYDOCK_LOCK=off)"));
    l.set_t_setup_title(t("App lock"));
    l.set_t_setup_desc(t("Encrypts the settings and asks for a password or PIN to open ProxyDock and to change its settings. A recovery phrase is made too: keep it somewhere safe"));
    l.set_t_first(t("Way to unlock"));
    l.set_t_secret(t("Password or PIN"));
    l.set_t_repeat(t("Type it again"));
    l.set_t_words(t("Recovery phrase"));
    l.set_t_words_desc(t("Words that open the settings when every other way is lost. More words are harder to guess"));
    l.set_t_turn_on(t("Turn on the lock"));
    l.set_t_lock_now(t("Lock now"));
    l.set_t_lock_now_desc(t("Locks the window and the tray panel; the proxies keep running"));
    l.set_t_ways(t("Ways to unlock"));
    l.set_t_remove(t("Remove"));
    l.set_t_add(t("Add a way"));
    l.set_t_add_desc(t(
        "A password, PIN, key file or {name} opens it. \"This OS account\" and a trusted network open only the data, with nobody there: the proxies start, the window still asks",
    ).replace("{name}", &tr(proxydock_core::hello::name())).into());
    l.set_t_keyfile(t("Key file"));
    l.set_t_choose(t("Choose..."));
    l.set_t_keyfile_make(t("Make a key file..."));
    l.set_t_keyfile_use(t("Use a file..."));
    l.set_t_hello_use(with_hello("Use {name}").into());
    l.set_t_hello_wait(with_hello("Waiting for {name}...").into());
    l.set_t_key_use(t("Use the key"));
    l.set_t_name(t("Name (optional)"));
    l.set_t_rename(t("Rename"));
    l.set_t_choose_way(t("Choose a way to unlock"));
    l.set_t_move_up(t("Move up"));
    l.set_t_move_down(t("Move down"));
    l.set_t_drag(t("Drag to change the order"));
    l.set_t_reorder(t("Change order"));
    l.set_t_done(t("Done"));
    l.set_t_order_desc(t("The first way is the one the lock screen shows first"));
    l.set_t_tray_way(t("Tray unlock"));
    l.set_t_tray_way_desc(t("The way the tray panel offers first. Unlocking there opens the tray only (its switches and groups): the window still asks. Unlocking the window opens the tray too"));
    l.set_t_tray_desc(t("Unlocks the tray only: the window still asks"));
    l.set_t_lock_title(t("Lock"));
    l.set_t_pause(t("Pause the lock"));
    l.set_t_pause_desc(t("While paused, ProxyDock does not lock by itself: not when idle, when the screen locks or the computer sleeps, or when the window opens. Changing settings still asks. Restarting the computer ends the pause; restarting ProxyDock does not"));
    l.set_pause_modes(strings(&[tr("Until I turn it back on"), tr("For a time")]));
    l.set_t_pause_start(t("Pause"));
    l.set_t_resume(t("Turn the automatic locks back on"));
    l.set_t_close(t("Close"));
    l.set_pause_labels(strings(&PAUSE_MINUTES.iter().map(|m| chip_text(*m)).collect::<Vec<_>>()));
    pause_show(app);
    l.set_t_tang_desc(t(
        "A company's Tang server (as Clevis uses for disks) opens the data by itself while this PC can reach it; the window still asks. Ask the administrator for the server's address and its signing key's thumbprint, and check that Look up shows the same one",
    ));
    l.set_t_tang_url(t("Server address"));
    l.set_t_tang_thp(t("Signing key thumbprint"));
    l.set_t_tang_look(t("Look up"));
    l.set_t_net_mac(t("Gateway MAC"));
    l.set_t_net_range(t("IP range"));
    l.set_t_net_ssid(t("Wi-Fi name"));
    l.set_t_net_dns(t("DNS suffix"));
    l.set_t_net_look(t("Use this network"));
    l.set_t_otp(t("Two-step code"));
    l.set_t_otp_desc(t("After the password, PIN or another way, a 6-digit code from an authenticator app on your phone is asked too. The recovery phrase opens without it"));
    l.set_t_otp_setup(t("Set up"));
    l.set_t_otp_scan(t("Scan this with an authenticator app (Google Authenticator, Microsoft Authenticator, 1Password, Aegis...), then type the code it shows"));
    l.set_t_otp_manual(t("Or type this key into the app by hand"));
    l.set_t_otp_code(t("Code"));
    l.set_t_otp_ask(t("Type the 6-digit code from your authenticator app"));
    l.set_t_otp_when(t("Ask for it"));
    l.set_t_otp_off(t("Turn off"));
    l.set_t_otp_on(t("Turn on"));
    l.set_t_otp_check(t("Check"));
    l.set_t_copy(t("Copy"));
    l.set_otp_when_choices(strings(&[tr("At every unlock"), tr("Only to confirm changes")]));
    l.set_t_net_desc(t("Opens the data by itself while this PC is on a network that meets every condition given (an office, say). Anyone on that network can fake these, so use it where a locked window is enough"));
    l.set_t_renew(t("Make a new phrase"));
    l.set_t_policy(t("When to lock"));
    l.set_t_on_open(t("Lock when the window opens"));
    l.set_t_on_open_desc(t("Asks each time the window opens, and locks the panel when the last window closes"));
    l.set_t_idle(t("Lock when idle"));
    l.set_t_idle_desc(if proxydock_core::presence::idle_seconds().is_some() {
        t("After this long without keyboard or mouse input")
    } else {
        t("After this long without using ProxyDock's window")
    });
    l.set_t_os_lock(t("Lock with the computer"));
    l.set_t_os_lock_desc(t("When the session is locked or the computer sleeps"));
    l.set_t_grace(t("Confirm changes again after"));
    l.set_t_grace_desc(t("After a confirmation, further changes go through for this long"));
    l.set_t_wipe(t("Wipe after failed attempts"));
    l.set_t_wipe_desc(t(
        "Deletes the settings after this many wrong attempts in a row. A copy of the files is not stopped by this",
    ));
    l.set_t_autostart(t("At sign-in"));
    l.set_t_autostart_desc(t(
        "For a PC only you use, opening with this OS account is easier: the proxies start and the window still asks",
    ));
    l.set_t_admin(t("Admin lock"));
    l.set_t_admin_desc(t(
        "Only the admin's ways can change settings; the other ways only open ProxyDock (for shared or company PCs)",
    ));
    l.set_t_admin_new(t("The admin's password"));
    l.set_t_admin_new_desc(t("A new password only the admin knows. The ways there are now only open ProxyDock"));
    l.set_t_off(t("Turn off the lock"));
    l.set_t_off_desc(t("Decrypts the settings again. The admin's way is asked again"));
    l.set_t_off_button(t("Turn off"));
    l.set_t_phrase_title(t("Your recovery phrase"));
    l.set_t_phrase_desc(t("Write these words down in order and keep them somewhere safe. They are shown only now"));
    l.set_t_phrase_next(t("I wrote it down"));
    l.set_t_phrase_check(t("Type two of the words to check"));
    l.set_t_phrase_done(t("Done"));
    l.set_t_admin_badge(t("Admin"));
    l.set_idle_choices(strings(
        &IDLE.iter().map(|&n| if n == 0 { tr("Never") } else { minutes(n) }).collect::<Vec<_>>(),
    ));
    l.set_grace_choices(strings(
        &GRACE.iter().map(|&n| if n == 0 { tr("Every time") } else { minutes(n) }).collect::<Vec<_>>(),
    ));
    l.set_wipe_choices(strings(
        &WIPE
            .iter()
            .map(|&n| if n == 0 { tr("Never") } else { tr("After {n} failures").replace("{n}", &n.to_string()) })
            .collect::<Vec<_>>(),
    ));
    l.set_autostart_choices(strings(&[tr("Ask to unlock"), tr("Open with this OS account")]));
    l.set_word_choices(strings(
        &WORDS.iter().map(|&n| tr("{n} words").replace("{n}", &n.to_string())).collect::<Vec<_>>(),
    ));
    l.set_setup_kinds(strings(&[tr("Password"), tr("PIN (6-12 digits)")]));
    add_kinds(app);
    // (the names of the kinds follow the language)
    STATE.with(|s| {
        let v = s.borrow().clone();
        if !v.is_null() {
            show(app, &v);
        }
    });
}

/// the core's "lock": the screens, the ways, the policy
pub fn show<H: LockHost>(app: &H, v: &Value) {
    STATE.with(|s| *s.borrow_mut() = v.clone());
    let l = app.lock();
    let b = |k: &str| v[k] == json!(true);
    l.set_enabled(b("enabled"));
    // (the panel: the tray's own lock, open with the window or by itself)
    let locked_key = if H::TRAY { "tray_locked" } else { "locked" };
    l.set_locked(b(locked_key));
    l.set_data_open(b("data_open"));
    l.set_may_change(b("may_change"));
    l.set_admin_separate(b("admin_separate"));
    l.set_admin_switch(b("admin_separate"));
    l.set_dev_bypass(b("dev_bypass"));
    l.set_paused(b("paused"));
    let until = v["pause_until"].as_i64().unwrap_or(0);
    l.set_pause_text(if !b("paused") {
        SharedString::default()
    } else if until == 0 {
        tr("Automatic locks are paused until you turn them back on").into()
    } else {
        tr("Automatic locks are paused until {time}")
            .replace("{time}", &proxydock_core::log::local_minute(until))
            .into()
    });
    l.set_idle_known(b("idle_known"));
    l.set_os_lock_known(b("os_lock_known"));
    l.set_os_available(b("os_secret"));
    let kinds: Vec<String> =
        v["kinds"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
    l.set_kind_titles(strings(&kinds.iter().map(|k| kind_title(k)).collect::<Vec<_>>()));
    l.set_kinds(strings(&kinds));
    // (in the core's order, the recovery phrase last: it is the way out when the others are lost)
    let mut listed: Vec<&Value> = v["slots"].as_array().into_iter().flatten().collect();
    listed.sort_by_key(|s| s["kind"] == json!("recovery"));
    let slots: Vec<LockSlot> = listed
        .into_iter()
        .map(|s| {
            let kind = s["kind"].as_str().unwrap_or("");
            let label = s["label"].as_str().unwrap_or("");
            let title = if label.is_empty() { kind_title(kind) } else { format!("{} · {label}", kind_title(kind)) };
            let when = date_of(s["created"].as_i64().unwrap_or(0));
            let mut desc = tr("Added {when}").replace("{when}", &when);
            if matches!(kind, "pin" | "os" | "hello") {
                desc = format!("{desc} · {}", tr("this PC and account only"));
            }
            let net = s["net"].as_str().unwrap_or("");
            if !net.is_empty() {
                desc = format!("{desc} · {net}");
            }
            LockSlot {
                id: s["id"].as_str().unwrap_or("").into(),
                kind: kind.into(),
                label: label.into(),
                title: title.into(),
                desc: desc.into(),
                admin: s["admin"] == json!(true),
                removable: kind != "recovery",
                movable: kind != "recovery",
            }
        })
        .collect();
    // the ways a form offers: each one that is typed or touched, named as the user named it, in the list's order
    // (the first is shown first)
    let asked = ["password", "pin", "keyfile", "hello", "fido2", "yubikey", "passkey", "recovery"];
    let mut ways: Vec<LockWay> = slots
        .iter()
        .filter(|s| asked.contains(&s.kind.as_str()))
        .map(|s| {
            let kind = kind_title(&s.kind);
            let (title, sub) =
                if s.label.is_empty() { (kind.into(), SharedString::new()) } else { (s.label.clone(), kind.into()) };
            LockWay { id: s.id.clone(), kind: s.kind.clone(), title, sub }
        })
        .collect();
    // the tray's way: chosen in the settings (else the first)
    let tray_slot = v["policy"]["tray_slot"].as_str().unwrap_or("");
    let tray_at = ways.iter().position(|w| w.id == tray_slot);
    let mut tray_names = vec![tr("The first in the list")];
    tray_names.extend(ways.iter().filter(|w| w.kind != "recovery").map(|w| w.title.to_string()));
    l.set_tray_way_names(strings(&tray_names));
    let tray_ids: Vec<String> = ways.iter().filter(|w| w.kind != "recovery").map(|w| w.id.to_string()).collect();
    l.set_tray_way_index(tray_ids.iter().position(|i| i == tray_slot).map_or(0, |i| i as i32 + 1));
    TRAY_IDS.with(|t| *t.borrow_mut() = tray_ids);
    if H::TRAY
        && let Some(i) = tray_at
    {
        let w = ways.remove(i);
        ways.insert(0, w);
    }
    l.set_ways(ModelRc::new(VecModel::from(ways)));
    l.set_has_os(slots.iter().any(|s| s.kind == "os"));
    l.set_movable_count(slots.iter().filter(|s| s.movable).count() as i32);
    // (locked, or a way too few to order: the order mode ends)
    if b(locked_key) || slots.iter().filter(|s| s.movable).count() < 2 {
        l.set_order_mode(false);
    }
    l.set_slots(ModelRc::new(VecModel::from(slots)));
    let p = &v["policy"];
    let pos = |list: &[u32], x: &Value, d: usize| {
        x.as_u64().and_then(|x| list.iter().position(|&n| u64::from(n) == x)).unwrap_or(d) as i32
    };
    l.set_lock_on_open(p["lock_on_open"] != json!(false));
    l.set_idle_index(pos(&IDLE, &p["idle_minutes"], 2));
    l.set_os_lock(p["lock_on_os_lock"] != json!(false));
    l.set_grace_index(pos(&GRACE, &p["grace_minutes"], 2));
    l.set_wipe_index(pos(&WIPE, &p["wipe_after"], 0));
    l.set_autostart_index(if p["autostart"] == json!("os") { 1 } else { 0 });
    let otp = p["otp"].as_str().unwrap_or("");
    l.set_otp_on(!otp.is_empty());
    if !otp.is_empty() {
        l.set_otp_setup_open(false);
    }
    l.set_otp_when(if otp == "change" { 1 } else { 0 });
    if !b("enabled") {
        l.set_otp_open(false);
    }
    if !b(locked_key) && !l.get_confirm_open() {
        // (open again: no refusal left on the screens)
        if l.get_wait() == 0 && !l.get_phrase_open() && !l.get_admin_open() {
            l.set_error(SharedString::new());
        }
    }
    if b("admin_separate") {
        l.set_admin_open(false);
        l.set_admin_pw(SharedString::new());
        l.set_admin_pw2(SharedString::new());
    }
    if b("enabled") {
        // (turned on: the first password is not kept in the fields)
        l.set_setup_secret(SharedString::new());
        l.set_setup_repeat(SharedString::new());
    }
    set_wait(app, v["wait"].as_i64().unwrap_or(0));
}

/// the seconds before the next try, counted down on the screen
fn set_wait<H: LockHost>(app: &H, secs: i64) {
    let l = app.lock();
    l.set_wait(secs.max(0) as i32);
    if secs <= 0 {
        WAIT_TIMER.with(|t| t.stop());
        return;
    }
    let weak = app.as_weak();
    WAIT_TIMER.with(|t| {
        t.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(1), move || {
            let Some(app) = weak.upgrade() else { return };
            let l = app.lock();
            let left = l.get_wait() - 1;
            l.set_wait(left.max(0));
            if left <= 0 {
                WAIT_TIMER.with(|t| t.stop());
                l.set_error(SharedString::new());
            } else {
                l.set_error(error_text("wait", left as i64, None).into());
            }
        });
    });
}

/// the other lock events: a confirmation asked, a refusal, the phrase to show
pub fn event<H: LockHost>(app: &H, v: &Value) {
    let l = app.lock();
    match v["ev"].as_str().unwrap_or("") {
        "lock" => {
            // (the code step is over once it opened, or the lock changed under it)
            let was_locked = l.get_locked();
            show(app, &v["lock"]);
            if !l.get_locked() || was_locked != l.get_locked() {
                l.set_otp_open(false);
            }
        }
        // a way was right: the second step's code now
        "lock_otp" => {
            show(app, &v["lock"]);
            l.set_confirm_open(false);
            l.set_otp_code(SharedString::new());
            l.set_otp_open(true);
        }
        // a new secret to scan
        "lock_otp_new" => {
            let uri = v["uri"].as_str().unwrap_or("");
            let secret = v["secret"].as_str().unwrap_or("");
            // (in groups of four, easier to type)
            let grouped: Vec<String> =
                secret.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect();
            if let Some(img) = qr_image(uri) {
                l.set_otp_qr(img);
            }
            l.set_otp_secret(grouped.join(" ").into());
            l.set_otp_setup_code(SharedString::new());
            l.set_otp_setup_when(0);
            l.set_error(SharedString::new());
            l.set_otp_setup_open(true);
        }
        "lock_confirm" => {
            show(app, &v["lock"]);
            l.set_error(SharedString::new());
            l.set_confirm_admin(v["admin"] == json!(true));
            l.set_confirm_open(true);
        }
        "lock_error" => {
            show(app, &v["lock"]);
            let code = v["code"].as_str().unwrap_or("");
            if matches!(code, "wiped" | "otp_missing") {
                l.set_otp_open(false);
            }
            l.set_error(error_text(code, v["wait"].as_i64().unwrap_or(0), v["left"].as_u64()).into());
        }
        // the networks now: the trusted network form starts from them
        "lock_net" => {
            let g = &v["suggest"];
            let t = |k: &str| SharedString::from(g[k].as_str().unwrap_or(""));
            l.set_net_mac(t("gateway_mac"));
            l.set_net_range(t("ip_range"));
            l.set_net_ssid(t("ssid"));
            l.set_net_dns(t("dns_suffix"));
            let f = &v["facts"];
            let list = |k: &str| -> Vec<String> {
                f[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
            };
            let mut parts = list("ips");
            for g in f["gateways"].as_array().into_iter().flatten() {
                let (ip, mac) = (g[0].as_str().unwrap_or(""), g[1].as_str().unwrap_or(""));
                parts.push(if mac.is_empty() { ip.to_string() } else { format!("{ip} ({mac})") });
            }
            parts.extend(list("ssids"));
            parts.extend(list("suffixes"));
            let now = if parts.is_empty() { tr("no network") } else { parts.join(" · ") };
            l.set_net_now(tr("Now: {net}").replace("{net}", &now).into());
        }
        "lock_phrase" => {
            let words: Vec<String> = v["phrase"].as_str().unwrap_or("").split(' ').map(String::from).collect();
            if words.len() < 2 {
                return;
            }
            // two different words to ask back
            let r = u64::from_str_radix(&proxydock_core::util::random_hex(8), 16).unwrap_or(7) as usize;
            let a = r % words.len();
            let b = (a + 1 + (r / words.len()) % (words.len() - 1)) % words.len();
            let (a, b) = (a.min(b), a.max(b));
            let rows: Vec<PhraseRow> = words
                .chunks(3)
                .enumerate()
                .map(|(i, c)| {
                    let cell =
                        |j: usize| c.get(j).map(|w| format!("{:>2}. {w}", i * 3 + j + 1)).unwrap_or_default().into();
                    PhraseRow { a: cell(0), b: cell(1), c: cell(2) }
                })
                .collect();
            l.set_phrase_rows(ModelRc::new(VecModel::from(rows)));
            l.set_phrase_ask_a(tr("Word {n}").replace("{n}", &(a + 1).to_string()).into());
            l.set_phrase_ask_b(tr("Word {n}").replace("{n}", &(b + 1).to_string()).into());
            PHRASE.with(|p| *p.borrow_mut() = (words, a, b));
            l.set_phrase_a(SharedString::new());
            l.set_phrase_b(SharedString::new());
            l.set_error(SharedString::new());
            l.set_phrase_step(0);
            l.set_phrase_open(true);
        }
        _ => {}
    }
}

/// what the buttons send
/// what Windows Hello or a security key gives (its text for the core), or the refusal's code
type Asked = Result<proxydock_core::seckey::Zeroizing<String>, &'static str>;

/// Ask Windows Hello or a key (on a thread: they block while waiting for the user), then send `make(its text)` to
/// the core; a refusal is shown in the window
fn with_device<H: LockHost>(
    app: &H,
    send: impl Fn(Value) + Send + 'static,
    waiting: String,
    ask: impl FnOnce() -> Asked + Send + 'static,
    make: impl FnOnce(String) -> Value + Send + 'static,
) {
    let l = app.lock();
    l.set_busy(true);
    l.set_busy_text(waiting.into());
    l.set_error(SharedString::new());
    let weak = app.as_weak();
    std::thread::spawn(move || {
        let code = match ask() {
            Ok(text) => {
                send(make(text.to_string()));
                None
            }
            Err(c) => Some(c),
        };
        let _ = weak.upgrade_in_event_loop(move |app| {
            let l = app.lock();
            l.set_busy(false);
            if let Some(c) = code {
                l.set_error(error_text(c, 0, None).into());
            }
        });
    });
}

/// the credentials the lock knows under `field` ("fido_creds", "passkey_creds"), from its last state
fn creds(field: &str) -> Vec<Vec<u8>> {
    STATE.with(|s| {
        let state = s.borrow();
        proxydock_core::seckey::fido::creds_of(state[field].as_array().into_iter().flatten().filter_map(Value::as_str))
    })
}

/// every credential of the lock's (a new key or phone that holds one is refused)
fn known_creds() -> Vec<Vec<u8>> {
    let mut all = creds("fido_creds");
    all.extend(creds("passkey_creds"));
    all
}

/// the core's challenge for a passkey, from its last state
fn challenge() -> Vec<u8> {
    let text = STATE.with(|s| s.borrow()["challenge"].as_str().unwrap_or("").to_string());
    proxydock_core::seckey::fido::creds_of([text.as_str()]).pop().unwrap_or_default()
}

/// what a lock form sends: Windows Hello and the security keys are asked first (a new FIDO2 key is registered)
fn submit<H: LockHost>(
    app: &H,
    send: &(impl Fn(Value) + Clone + Send + 'static),
    cmd: &'static str,
    kind: &str,
    text: &str,
) {
    let hwnd = crate::owner_hwnd(app) as isize;
    let make = move |kind: &'static str| move |t: String| json!({"cmd": cmd, "kind": kind, "text": t});
    match kind {
        "hello" => with_device(
            app,
            send.clone(),
            with_hello("Waiting for {name}..."),
            || proxydock_core::hello::sign_text().map_err(|e| e.code()),
            make("hello"),
        ),
        "fido2" if cmd == "lock_add" => {
            let known = known_creds();
            with_device(
                app,
                send.clone(),
                tr("Touch the key twice: once to register it, once to check it"),
                move || proxydock_core::seckey::fido::add_text(hwnd, &known).map_err(|e| e.code()),
                make("fido2"),
            )
        }
        "fido2" => {
            let creds = creds("fido_creds");
            with_device(
                app,
                send.clone(),
                tr("Touch the key when it blinks"),
                move || proxydock_core::seckey::fido::unlock_text(hwnd, &creds).map_err(|e| e.code()),
                make("fido2"),
            )
        }
        "passkey" if cmd == "lock_add" => {
            let known = known_creds();
            with_device(
                app,
                send.clone(),
                tr("Approve on the phone (choose \"iPhone, iPad or Android device\" in the Windows window)"),
                move || proxydock_core::seckey::fido::passkey_add_text(hwnd, &known).map_err(|e| e.code()),
                make("passkey"),
            )
        }
        "passkey" => {
            let (creds, challenge) = (creds("passkey_creds"), challenge());
            with_device(
                app,
                send.clone(),
                tr("Approve on the phone"),
                move || {
                    proxydock_core::seckey::fido::passkey_unlock_text(hwnd, &creds, &challenge).map_err(|e| e.code())
                },
                make("passkey"),
            )
        }
        "yubikey" => with_device(
            app,
            send.clone(),
            tr("Touch the key when it blinks"),
            || proxydock_core::seckey::yubikey::respond_text().map_err(|e| e.code()),
            make("yubikey"),
        ),
        _ => send(json!({"cmd": cmd, "kind": kind, "text": text})),
    }
}

/// A key file to unlock with, picked in a dialog (busy meanwhile: the tray's panel stays open)
fn keyfile_choose<H: LockHost>(app: &H) {
    let owner = owner_hwnd(app);
    let weak = app.as_weak();
    let filter = tr("Key files (*.key);;All files (*)");
    app.lock().set_busy(true);
    app.lock().set_busy_text(SharedString::new());
    std::thread::spawn(move || {
        let p = proxydock::filedlg::open(owner, &tr("Key file"), &filter);
        let _ = weak.upgrade_in_event_loop(move |app| {
            let l = app.lock();
            l.set_busy(false);
            if let Some(p) = p {
                l.set_keyfile_path(p.display().to_string().into());
                l.set_error(SharedString::new());
            }
        });
    });
}

/// The tray's panel: its own unlock (a way, then the second step's code when it is asked)
pub fn panel_callbacks(p: &Panel, send: impl Fn(Value) + Clone + Send + 'static) {
    let l = p.lock();
    let s = send.clone();
    let weak = p.as_weak();
    l.on_unlock(move |kind, text| {
        if let Some(p) = weak.upgrade() {
            submit(&p, &s, "lock_unlock", &kind, &text);
        }
    });
    let weak = p.as_weak();
    l.on_keyfile_choose(move || {
        if let Some(p) = weak.upgrade() {
            keyfile_choose(&p);
        }
    });
    let s = send.clone();
    l.on_otp_submit(move |code| s(json!({"cmd": "lock_otp", "text": code.as_str()})));
    l.on_confirm_cancel(move || send(json!({"cmd": "lock_cancel"})));
}

/// the name typed for the way being added, taken when it is sent (the add may finish on another thread)
static ADD_LABEL: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// keep the name typed for a new way for the `lock_add` that follows, and empty the field
fn take_label(app: &App) {
    let l = app.lock();
    if let Ok(mut label) = ADD_LABEL.lock() {
        *label = l.get_add_label().trim().to_string();
    }
    l.set_add_label(SharedString::new());
}

pub fn callbacks(app: &App, send: impl Fn(Value) + Clone + Send + 'static) {
    // (a new way goes with the name typed for it)
    let send = move |mut v: Value| {
        if v["cmd"] == "lock_add" {
            v["label"] = json!(ADD_LABEL.lock().map(|mut l| std::mem::take(&mut *l)).unwrap_or_default());
        }
        send(v)
    };
    let l = app.lock();
    // (whether Windows Hello is set up: asked once, it takes a moment)
    let weak = app.as_weak();
    std::thread::spawn(move || {
        let ok = proxydock_core::hello::available();
        let fido = proxydock_core::seckey::fido::available();
        let _ = weak.upgrade_in_event_loop(move |app| {
            HELLO_OK.with(|h| h.set(ok));
            FIDO_OK.with(|h| h.set(fido));
            add_kinds(&app);
        });
    });
    let s = send.clone();
    let weak = app.as_weak();
    l.on_unlock(move |kind, text| {
        let Some(app) = weak.upgrade() else { return };
        // (a confirmation closes when the core answers with the lock open; a refusal reopens it)
        app.lock().set_confirm_open(false);
        submit(&app, &s, "lock_unlock", &kind, &text);
    });
    let s = send.clone();
    l.on_confirm_cancel(move || s(json!({"cmd": "lock_cancel"})));
    let s = send.clone();
    l.on_lock_now(move || s(json!({"cmd": "lock_now"})));
    let weak = app.as_weak();
    l.on_pause_toggle(move |i| {
        let Some(app) = weak.upgrade() else { return };
        PAUSE_ON.with(|p| {
            if let Some(on) = p.borrow_mut().get_mut(i as usize) {
                *on = !*on;
            }
        });
        pause_show(&app);
    });
    let weak = app.as_weak();
    l.on_pause_refresh(move || {
        if let Some(app) = weak.upgrade() {
            pause_show(&app);
        }
    });
    let s = send.clone();
    let weak = app.as_weak();
    l.on_pause_start(move || {
        let Some(app) = weak.upgrade() else { return };
        let minutes = if app.lock().get_pause_mode() == 0 { 0 } else { pause_minutes() };
        s(json!({"cmd": "lock_pause", "minutes": minutes}));
    });
    let s = send.clone();
    l.on_resume(move || s(json!({"cmd": "lock_resume"})));
    let s = send.clone();
    let weak = app.as_weak();
    l.on_setup(move |kind, text, repeat, words| {
        let Some(app) = weak.upgrade() else { return };
        if text != repeat {
            app.lock().set_error(error_text("mismatch", 0, None).into());
            return;
        }
        let kind = if kind == 1 { "pin" } else { "password" };
        let words = WORDS.get(words as usize).copied().unwrap_or(12);
        s(json!({"cmd": "lock_setup", "kind": kind, "text": text.as_str(), "words": words}));
    });
    let s = send.clone();
    let weak = app.as_weak();
    l.on_add(move |kind, text| {
        let Some(app) = weak.upgrade() else { return };
        take_label(&app);
        submit(&app, &s, "lock_add", &kind, &text);
    });
    let s = send.clone();
    let weak = app.as_weak();
    l.on_keyfile_add(move |make| {
        let Some(app) = weak.upgrade() else { return };
        take_label(&app);
        let owner = owner_hwnd(&app);
        let s = s.clone();
        let filter = tr("Key files (*.key);;All files (*)");
        std::thread::spawn(move || {
            let path = if make {
                proxydock::filedlg::save(owner, &tr("Make a key file..."), &filter, "ProxyDock.key")
            } else {
                proxydock::filedlg::open(owner, &tr("Use a file..."), &filter)
            };
            if let Some(p) = path {
                s(json!({"cmd": "lock_add", "kind": "keyfile", "text": p.display().to_string(), "make": make}));
            }
        });
    });
    let weak = app.as_weak();
    l.on_keyfile_choose(move || {
        if let Some(app) = weak.upgrade() {
            keyfile_choose(&app);
        }
    });
    let s = send.clone();
    l.on_net_look(move || s(json!({"cmd": "lock_net_look"})));
    // a key server: its signing keys' thumbprints (to compare with the administrator's), then a binding to it
    let weak = app.as_weak();
    l.on_tang_look(move || {
        let Some(app) = weak.upgrade() else { return };
        let l = app.lock();
        let Some(url) = proxydock_core::tang::clean_url(l.get_tang_url().as_str()) else {
            l.set_error(error_text("tang_url", 0, None).into());
            return;
        };
        l.set_busy(true);
        l.set_busy_text(tr("Asking the key server...").into());
        l.set_error(SharedString::new());
        let weak = app.as_weak();
        std::thread::spawn(move || {
            let got = proxydock_core::tang::advertise(&url);
            let _ = weak.upgrade_in_event_loop(move |app| {
                let l = app.lock();
                l.set_busy(false);
                match got {
                    Ok(adv) => {
                        l.set_tang_url(url.into());
                        l.set_tang_thp(adv.signers.join(" ").into());
                    }
                    Err(e) => l.set_error(error_text(e.code(), 0, None).into()),
                }
            });
        });
    });
    let s = send.clone();
    let weak = app.as_weak();
    l.on_tang_add(move || {
        let Some(app) = weak.upgrade() else { return };
        take_label(&app);
        let l = app.lock();
        let Some(url) = proxydock_core::tang::clean_url(l.get_tang_url().as_str()) else {
            l.set_error(error_text("tang_url", 0, None).into());
            return;
        };
        let thp = l.get_tang_thp().trim().to_string();
        with_device(
            &app,
            s.clone(),
            tr("Asking the key server..."),
            move || {
                proxydock_core::tang::provision(&url, &thp)
                    .map(|(b, k)| proxydock_core::tang::text(&b, &k))
                    .map_err(|e| e.code())
            },
            |text| json!({"cmd": "lock_add", "kind": "tang", "text": text}),
        );
    });
    let s = send.clone();
    let weak = app.as_weak();
    l.on_net_add(move || {
        let Some(app) = weak.upgrade() else { return };
        take_label(&app);
        let l = app.lock();
        let rules = json!({
            "gateway_mac": l.get_net_mac().as_str(),
            "ip_range": l.get_net_range().as_str(),
            "ssid": l.get_net_ssid().as_str(),
            "dns_suffix": l.get_net_dns().as_str(),
        });
        s(json!({"cmd": "lock_add", "kind": "network", "text": rules.to_string()}));
    });
    let s = send.clone();
    l.on_remove(move |id| s(json!({"cmd": "lock_remove", "id": id.as_str()})));
    // a way moved in the list (dragged, or the arrows): the new order of every way
    let s = send.clone();
    let weak = app.as_weak();
    l.on_move_way(move |from, to| {
        let Some(app) = weak.upgrade() else { return };
        let l = app.lock();
        let mut ids: Vec<(SharedString, bool)> = l.get_slots().iter().map(|s| (s.id, s.movable)).collect();
        let movable = ids.iter().filter(|s| s.1).count() as i32;
        let (from, to) = (from, to.clamp(0, (movable - 1).max(0)));
        if from == to || from < 0 || from >= movable {
            return;
        }
        let w = ids.remove(from as usize);
        ids.insert(to as usize, w);
        let ids: Vec<&str> = ids.iter().map(|s| s.0.as_str()).collect();
        s(json!({"cmd": "lock_order", "ids": ids}));
    });
    let s = send.clone();
    l.on_rename(move |id, label| s(json!({"cmd": "lock_rename", "id": id.as_str(), "label": label.trim()})));
    let s = send.clone();
    l.on_renew(move |words| {
        let words = WORDS.get(words as usize).copied().unwrap_or(12);
        s(json!({"cmd": "lock_renew", "words": words}));
    });
    let s = send.clone();
    let weak = app.as_weak();
    l.on_set_policy(move || {
        let Some(app) = weak.upgrade() else { return };
        let l = app.lock();
        let at = |list: &[u32], i: i32| list.get(i.max(0) as usize).copied().unwrap_or(0);
        let policy = json!({
            "lock_on_open": l.get_lock_on_open(),
            "idle_minutes": at(&IDLE, l.get_idle_index()),
            "lock_on_os_lock": l.get_os_lock(),
            "grace_minutes": at(&GRACE, l.get_grace_index()),
            "wipe_after": at(&WIPE, l.get_wipe_index()),
            "autostart": if l.get_autostart_index() == 1 { "os" } else { "prompt" },
            // (only when it is asked: on and off have their own commands)
            "otp": if !l.get_otp_on() { "" } else if l.get_otp_when() == 1 { "change" } else { "unlock" },
            "tray_slot": TRAY_IDS.with(|t| {
                let i = l.get_tray_way_index();
                if i <= 0 { String::new() } else { t.borrow().get(i as usize - 1).cloned().unwrap_or_default() }
            }),
        });
        // (shown as the core has it until it is saved: a refusal or a confirmation puts it back)
        STATE.with(|st| {
            let v = st.borrow().clone();
            if !v.is_null() {
                show(&app, &v);
            }
        });
        s(json!({"cmd": "lock_policy", "policy": policy}));
    });
    let s = send.clone();
    let weak = app.as_weak();
    l.on_set_admin(move |on, text| {
        let Some(app) = weak.upgrade() else { return };
        if on && text.is_empty() {
            app.lock().set_error(error_text("mismatch", 0, None).into());
            return;
        }
        s(json!({"cmd": "lock_admin", "on": on, "kind": "password", "text": text.as_str()}));
    });
    let s = send.clone();
    let weak = app.as_weak();
    l.on_disable(move |kind, text| {
        let Some(app) = weak.upgrade() else { return };
        submit(&app, &s, "lock_disable", &kind, &text);
    });
    let weak = app.as_weak();
    l.on_phrase_check(move |a, b| {
        let Some(app) = weak.upgrade() else { return };
        let l = app.lock();
        let ok = PHRASE.with(|p| {
            let p = p.borrow();
            let same = |typed: &str, i: usize| p.0.get(i).is_some_and(|w| w.eq_ignore_ascii_case(typed.trim()));
            same(&a, p.1) && same(&b, p.2)
        });
        if ok {
            PHRASE.with(|p| *p.borrow_mut() = (Vec::new(), 0, 0));
            l.set_phrase_rows(ModelRc::new(VecModel::from(Vec::<PhraseRow>::new())));
            l.set_phrase_open(false);
            l.set_phrase_a(SharedString::new());
            l.set_phrase_b(SharedString::new());
            l.set_error(SharedString::new());
        } else {
            l.set_error(error_text("phrase_wrong", 0, None).into());
        }
    });
    l.on_phrase_close(move || {});
    let s = send.clone();
    l.on_otp_submit(move |code| s(json!({"cmd": "lock_otp", "text": code.as_str()})));
    let s = send.clone();
    l.on_otp_new(move || s(json!({"cmd": "lock_otp_new"})));
    let s = send.clone();
    l.on_otp_turn_on(move |code, when| {
        let when = if when == 1 { "change" } else { "unlock" };
        s(json!({"cmd": "lock_otp_on", "code": code.as_str(), "when": when}));
    });
    let s = send.clone();
    l.on_otp_turn_off(move || s(json!({"cmd": "lock_otp_off"})));
    let weak = app.as_weak();
    l.on_otp_copy(move || {
        let Some(app) = weak.upgrade() else { return };
        let key: String = app.lock().get_otp_secret().chars().filter(|c| *c != ' ').collect();
        if set_clipboard_text(&key) {
            show_toast(&app, &tr("Copied to the clipboard"), false, 3.0);
        }
    });
    l.on_strength(|pw| strength(&pw).into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        // (noon UTC: the same day in every time zone within 11 hours)
        assert_eq!(date_of(1_766_145_600), "2025-12-19");
    }

    #[test]
    fn strength_words() {
        assert_eq!(strength(""), "");
        assert!(strength("abc").contains(&tr("too short")));
        assert!(strength("aaaaaaaaaaaa").contains(&tr("weak")));
        assert!(strength("correct horse battery").contains(&tr("strong")));
    }
}
