//! The window's side of the app lock (proxydock-ui only; `#[path]` from the bin): the lock screen, the confirmation
//! of changes, the recovery phrase shown once, Settings > App lock and security, all from the core's "lock" event.

use super::*;

/// idle minutes, grace minutes and failures offered (the core keeps any value in range)
const IDLE: [u32; 5] = [0, 5, 10, 15, 30];
const GRACE: [u32; 5] = [0, 1, 5, 15, 30];
const WIPE: [u32; 4] = [0, 5, 10, 20];
const WORDS: [u32; 3] = [12, 18, 24];

thread_local! {
    /// the recovery phrase being shown (its words) and the two asked back (indexes)
    static PHRASE: std::cell::RefCell<(Vec<String>, usize, usize)> = const { std::cell::RefCell::new((Vec::new(), 0, 0)) };
    /// counts the wait before the next try down on the lock screen
    static WAIT_TIMER: slint::Timer = slint::Timer::default();
    /// the lock as the core last told it
    static STATE: std::cell::RefCell<Value> = const { std::cell::RefCell::new(Value::Null) };
}

pub fn kind_title(kind: &str) -> String {
    tr(match kind {
        "password" => "Password",
        "pin" => "PIN",
        "recovery" => "Recovery phrase",
        _ => "This OS account",
    })
}

fn strings(v: &[String]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(v.iter().map(|s| SharedString::from(s.as_str())).collect::<Vec<_>>()))
}

/// "YYYY-MM-DD" of a unix time (the day it was added: UTC is close enough)
fn date_of(ts: i64) -> String {
    // (days since 1970 -> civil date, Howard Hinnant's algorithm)
    let z = ts.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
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
        other => other.to_string(),
    }
}

pub fn labels(app: &App) {
    let l = app.global::<AppLock>();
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
        "A password or PIN opens it on this PC; \"This OS account\" opens it without typing (for unlocking at sign-in)",
    ));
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
    l.set_add_kinds(strings(&[tr("Password"), tr("PIN (6-12 digits)"), kind_title("os")]));
    // (the names of the kinds follow the language)
    STATE.with(|s| {
        let v = s.borrow().clone();
        if !v.is_null() {
            show(app, &v);
        }
    });
}

/// the core's "lock": the screens, the ways, the policy
pub fn show(app: &App, v: &Value) {
    STATE.with(|s| *s.borrow_mut() = v.clone());
    let l = app.global::<AppLock>();
    let b = |k: &str| v[k] == json!(true);
    l.set_enabled(b("enabled"));
    l.set_locked(b("locked"));
    l.set_data_open(b("data_open"));
    l.set_may_change(b("may_change"));
    l.set_admin_separate(b("admin_separate"));
    l.set_admin_switch(b("admin_separate"));
    l.set_dev_bypass(b("dev_bypass"));
    l.set_idle_known(b("idle_known"));
    l.set_os_lock_known(b("os_lock_known"));
    l.set_os_available(b("os_secret"));
    let kinds: Vec<String> =
        v["kinds"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
    l.set_kind_titles(strings(&kinds.iter().map(|k| kind_title(k)).collect::<Vec<_>>()));
    l.set_kinds(strings(&kinds));
    let slots: Vec<LockSlot> = v["slots"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            let kind = s["kind"].as_str().unwrap_or("");
            let label = s["label"].as_str().unwrap_or("");
            let title = if label.is_empty() { kind_title(kind) } else { format!("{} · {label}", kind_title(kind)) };
            let when = date_of(s["created"].as_i64().unwrap_or(0));
            let mut desc = tr("Added {when}").replace("{when}", &when);
            if matches!(kind, "pin" | "os") {
                desc = format!("{desc} · {}", tr("this PC and account only"));
            }
            LockSlot {
                id: s["id"].as_str().unwrap_or("").into(),
                kind: kind.into(),
                title: title.into(),
                desc: desc.into(),
                admin: s["admin"] == json!(true),
                removable: kind != "recovery",
            }
        })
        .collect();
    l.set_has_os(slots.iter().any(|s| s.kind == "os"));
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
    if !b("locked") && !l.get_confirm_open() {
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
fn set_wait(app: &App, secs: i64) {
    let l = app.global::<AppLock>();
    l.set_wait(secs.max(0) as i32);
    if secs <= 0 {
        WAIT_TIMER.with(|t| t.stop());
        return;
    }
    let weak = app.as_weak();
    WAIT_TIMER.with(|t| {
        t.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(1), move || {
            let Some(app) = weak.upgrade() else { return };
            let l = app.global::<AppLock>();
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
pub fn event(app: &App, v: &Value) {
    let l = app.global::<AppLock>();
    match v["ev"].as_str().unwrap_or("") {
        "lock" => show(app, &v["lock"]),
        "lock_confirm" => {
            show(app, &v["lock"]);
            l.set_error(SharedString::new());
            l.set_confirm_admin(v["admin"] == json!(true));
            l.set_confirm_open(true);
        }
        "lock_error" => {
            show(app, &v["lock"]);
            let code = v["code"].as_str().unwrap_or("");
            l.set_error(error_text(code, v["wait"].as_i64().unwrap_or(0), v["left"].as_u64()).into());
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
pub fn callbacks(app: &App, send: impl Fn(Value) + Clone + 'static) {
    let l = app.global::<AppLock>();
    let s = send.clone();
    let weak = app.as_weak();
    l.on_unlock(move |kind, text| {
        if let Some(app) = weak.upgrade() {
            // (a confirmation closes when the core answers with the lock open; a refusal reopens it)
            app.global::<AppLock>().set_confirm_open(false);
        }
        s(json!({"cmd": "lock_unlock", "kind": kind.as_str(), "text": text.as_str()}));
    });
    let s = send.clone();
    l.on_confirm_cancel(move || s(json!({"cmd": "lock_cancel"})));
    let s = send.clone();
    l.on_lock_now(move || s(json!({"cmd": "lock_now"})));
    let s = send.clone();
    let weak = app.as_weak();
    l.on_setup(move |kind, text, repeat, words| {
        let Some(app) = weak.upgrade() else { return };
        if text != repeat {
            app.global::<AppLock>().set_error(error_text("mismatch", 0, None).into());
            return;
        }
        let kind = if kind == 1 { "pin" } else { "password" };
        let words = WORDS.get(words as usize).copied().unwrap_or(12);
        s(json!({"cmd": "lock_setup", "kind": kind, "text": text.as_str(), "words": words}));
    });
    let s = send.clone();
    l.on_add(move |kind, text| {
        let kind = ["password", "pin", "os"].get(kind as usize).copied().unwrap_or("password");
        s(json!({"cmd": "lock_add", "kind": kind, "text": text.as_str()}));
    });
    let s = send.clone();
    l.on_remove(move |id| s(json!({"cmd": "lock_remove", "id": id.as_str()})));
    let s = send.clone();
    l.on_renew(move |words| {
        let words = WORDS.get(words as usize).copied().unwrap_or(12);
        s(json!({"cmd": "lock_renew", "words": words}));
    });
    let s = send.clone();
    let weak = app.as_weak();
    l.on_set_policy(move || {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<AppLock>();
        let at = |list: &[u32], i: i32| list.get(i.max(0) as usize).copied().unwrap_or(0);
        let policy = json!({
            "lock_on_open": l.get_lock_on_open(),
            "idle_minutes": at(&IDLE, l.get_idle_index()),
            "lock_on_os_lock": l.get_os_lock(),
            "grace_minutes": at(&GRACE, l.get_grace_index()),
            "wipe_after": at(&WIPE, l.get_wipe_index()),
            "autostart": if l.get_autostart_index() == 1 { "os" } else { "prompt" },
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
            app.global::<AppLock>().set_error(error_text("mismatch", 0, None).into());
            return;
        }
        s(json!({"cmd": "lock_admin", "on": on, "kind": "password", "text": text.as_str()}));
    });
    let s = send.clone();
    l.on_disable(move |kind, text| s(json!({"cmd": "lock_disable", "kind": kind.as_str(), "text": text.as_str()})));
    let weak = app.as_weak();
    l.on_phrase_check(move |a, b| {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<AppLock>();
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
    l.on_strength(|pw| strength(&pw).into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(date_of(0), "1970-01-01");
        assert_eq!(date_of(1_766_102_400), "2025-12-19");
    }

    #[test]
    fn strength_words() {
        assert_eq!(strength(""), "");
        assert!(strength("abc").contains(&tr("too short")));
        assert!(strength("aaaaaaaaaaaa").contains(&tr("weak")));
        assert!(strength("correct horse battery").contains(&tr("strong")));
    }
}
