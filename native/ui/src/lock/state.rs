//! The core's "lock" object (controller/applock.rs `lock_json`) as the window needs it, and the words for its
//! ways and refusals (as ui_lock.rs says them).

use proxydock_core::i18n::tr;
use serde_json::Value;

/// A way to unlock that is typed or touched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Way {
    pub id: String,
    pub kind: String,
    /// as the user named it (else its kind)
    pub title: String,
}

impl Way {
    /// Windows Hello and the keys ask for themselves: nothing is typed
    pub fn asks_itself(&self) -> bool {
        matches!(self.kind.as_str(), "hello" | "fido2" | "yubikey" | "passkey")
    }

    pub fn icon(&self) -> &'static str {
        kind_icon(&self.kind)
    }
}

pub fn kind_icon(kind: &str) -> &'static str {
    match kind {
        "password" => "password",
        "pin" => "pin",
        "recovery" => "history",
        "keyfile" => "description",
        "hello" => "fingerprint",
        "fido2" => "passkey",
        "yubikey" => "key",
        "passkey" => "smartphone",
        "network" => "network_check",
        "tang" => "dns",
        _ => "login",
    }
}

/// Whose lock it is: the window's, or the tray's (its panel's), which opens with the window or by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Window,
    Tray,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LockState {
    pub enabled: bool,
    pub locked: bool,
    /// the ways a form offers, in the user's order, the recovery phrase last
    pub ways: Vec<Way>,
    /// seconds before the next try
    pub wait: i64,
    pub fido_creds: Vec<String>,
    pub passkey_creds: Vec<String>,
    pub challenge: String,
}

impl LockState {
    pub fn parse(v: &Value, place: Place) -> Self {
        let on = |k: &str| v[k] == Value::Bool(true);
        let text = |v: &Value| v.as_str().unwrap_or("").to_string();
        let list = |k: &str| v[k].as_array().into_iter().flatten().map(text).collect();
        const ASKED: [&str; 8] = ["password", "pin", "keyfile", "hello", "fido2", "yubikey", "passkey", "recovery"];
        let mut ways: Vec<Way> = v["slots"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| (text(&s["id"]), text(&s["kind"]), text(&s["label"])))
            .filter(|(_, kind, _)| ASKED.contains(&kind.as_str()))
            .map(|(id, kind, label)| {
                let name = kind_title(&kind);
                let title = if label.is_empty() { name } else { format!("{label} · {name}") };
                Way { id, kind, title }
            })
            .collect();
        // (the tray has a way of its own to offer first, chosen in the settings)
        let first = v["policy"]["tray_slot"].as_str().filter(|_| place == Place::Tray);
        ways.sort_by_key(|w| (Some(w.id.as_str()) != first, w.kind == "recovery"));
        Self {
            enabled: on("enabled"),
            locked: on(if place == Place::Tray { "tray_locked" } else { "locked" }),
            ways,
            wait: v["wait"].as_i64().unwrap_or(0).max(0),
            fido_creds: list("fido_creds"),
            passkey_creds: list("passkey_creds"),
            challenge: text(&v["challenge"]),
        }
    }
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

/// a text with the system's own approval in it: Windows Hello, Touch ID or the fingerprint
pub fn with_hello(text: &str) -> String {
    tr(text).replace("{name}", &tr(proxydock_core::hello::name()))
}

/// The words for a refusal.
pub fn error_text(code: &str, wait: i64, left: Option<u64>) -> String {
    match code {
        "wrong" => match left {
            Some(n) => tr("Wrong. {n} more wrong attempts wipe the settings").replace("{n}", &n.to_string()),
            None => tr("Wrong. Try again"),
        },
        "wait" => tr("Too many wrong attempts: wait {n} seconds").replace("{n}", &wait.to_string()),
        "wiped" => tr("Too many wrong attempts: the settings were wiped"),
        "no_slot" => tr("That way is not set up"),
        "admin_needed" => tr("Only the admin can do this: confirm with the admin's way"),
        "password_short" => tr("A password needs at least 8 characters"),
        "pin_digits" => tr("A PIN is 6 to 12 digits"),
        "recovery_kept" => tr("The recovery phrase cannot be removed, only made again"),
        "last_way" => tr("Keep at least one password or PIN"),
        "last_admin_way" => tr("Keep at least one way for the admin besides the recovery phrase"),
        "no_user_way" => tr("Add a way for the users first: the admin lock leaves them without one"),
        "os_slot_needed" => tr("Add \"This OS account\" as a way to unlock first"),
        "mismatch" => tr("The two entries are not the same"),
        "phrase_wrong" => tr("Those words do not match the phrase"),
        "keyfile_write" => tr("The key file could not be saved there"),
        "keyfile_small" => tr("That file is too small to be a key file (16 bytes at least)"),
        "already unlocks with Windows Hello" => with_hello("{name} is already a way to unlock"),
        "key_added" => tr("That key is already a way to unlock"),
        "tang_unreachable" => tr("The key server did not answer"),
        "tang_bad" => tr("That is not a Tang key server, or its answer is damaged"),
        "tang_untrusted" => tr("The server's signing key does not have that thumbprint"),
        "tang_url" => tr("Type the server's address, like http://tang.corp.example:7500"),
        "already unlocks with that key server" => tr("That key server is already a way to unlock"),
        "net_empty" => tr("Give at least one condition"),
        "net_mac" => tr("That is not a MAC address (like 00:11:22:33:44:55)"),
        "net_range" => tr("That is not an IP range (like 192.168.0.0/24)"),
        "file" => tr("The lock file could not be read"),
        "keyfile_read" => tr("The key file could not be read"),
        "hello_unavailable" => with_hello("{name} is not set up on this PC"),
        "hello_cancelled" => with_hello("{name} was cancelled"),
        "hello_failed" => with_hello("{name} did not work"),
        "key_unavailable" => tr("Security keys cannot be used on this system yet"),
        "key_missing" => tr("No key answered: plug it in (a YubiKey needs slot 2 set to HMAC-SHA1 challenge-response)"),
        "key_cancelled" => tr("The security key was cancelled"),
        "key_timeout" => tr("The key was not touched in time"),
        "key_failed" => tr("The security key did not work"),
        "key_no_secret" => tr(
            "This key or phone cannot give the secret the lock needs (hmac-secret / PRF). A phone can be added as \"Phone passkey (this PC)\" instead",
        ),
        "bad_input" => tr("That cannot be used"),
        "otp_wrong" => tr("That code is not right: check the phone's clock and try the next one"),
        "otp_missing" => tr("The two-step code cannot be checked: open with the recovery phrase"),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_typed_or_touched_ways_the_phrase_last() {
        let s = LockState::parse(
            &json!({"enabled": true, "locked": true, "wait": -3, "challenge": "ab", "slots": [
            {"id": "r", "kind": "recovery", "label": ""}, {"id": "o", "kind": "os", "label": ""},
            {"id": "p", "kind": "pin", "label": "Desk"}, {"id": "n", "kind": "network", "label": ""},
            {"id": "h", "kind": "hello", "label": ""}]}),
            Place::Window,
        );
        assert_eq!(s.ways.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), ["p", "h", "r"]);
        assert!(s.ways[0].title.starts_with("Desk · "));
        assert!(s.enabled && s.locked && s.wait == 0 && s.ways[1].asks_itself() && !s.ways[2].asks_itself());
    }

    #[test]
    fn the_tray_has_its_own_lock_and_first_way() {
        let v = json!({"enabled": true, "locked": true, "tray_locked": false, "policy": {"tray_slot": "p"}, "slots": [
            {"id": "w", "kind": "password", "label": ""}, {"id": "p", "kind": "pin", "label": ""}]});
        let (window, tray) = (LockState::parse(&v, Place::Window), LockState::parse(&v, Place::Tray));
        assert_eq!((window.locked, window.ways[0].id.as_str()), (true, "w"));
        assert_eq!((tray.locked, tray.ways[0].id.as_str()), (false, "p"));
    }

    #[test]
    fn a_core_without_a_lock_locks_nothing() {
        assert_eq!(LockState::parse(&json!({}), Place::Window), LockState::default());
        assert_eq!(LockState::parse(&Value::Null, Place::Tray), LockState::default());
    }

    #[test]
    fn refusals_say_their_numbers() {
        assert!(error_text("wait", 42, None).contains("42"));
        assert!(error_text("wrong", 0, Some(3)).contains('3'));
        assert_eq!(error_text("something new", 0, None), "something new");
    }
}
