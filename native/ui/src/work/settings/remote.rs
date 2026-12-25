//! Settings > Remote access: the web dashboard (its address, HTTPS, sign-in) and the subscription other devices
//! read, as rows. What the core keeps of a password or a token is only that there is one.

use routedock_core::i18n::tr;
use serde_json::{Value, json};

use super::{Do, Kind, Row, Section, Settings};

/// The values typed in to be kept by the core and never sent back.
pub const SECRETS: [&str; 2] = ["web_ui_password", "web_ui_acme_cf_token"];
/// the shortest dashboard password the core takes
pub const PASSWORD_MIN: usize = 8;

/// "web_ui_tls": where the certificate comes from
const SELF_SIGNED: u64 = 1;
const FILES: u64 = 2;
const LETS_ENCRYPT: u64 = 3;

/// An address with a secret in it, and what makes a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Address {
    Dashboard,
    Subscription,
}

impl Address {
    /// What is asked before a new one is made, and what is sent on "yes".
    pub fn renew(self) -> (String, Value) {
        match self {
            Address::Dashboard => (
                tr("Make a new dashboard address? The old one stops working at once and every device signs in again."),
                json!({"cmd": "web_ui_rotate"}),
            ),
            Address::Subscription => (
                tr(
                    "Make a new subscription address? The old one stops working at once; other devices need the new one.",
                ),
                json!({"cmd": "sub_serve_rotate"}),
            ),
        }
    }

    pub fn title(self) -> String {
        match self {
            Address::Dashboard => tr("Web dashboard"),
            Address::Subscription => tr("Subscription for other devices"),
        }
    }
}

fn row(key: &'static str, label: &str, desc: &str, kind: Kind) -> Row {
    let desc = if desc.is_empty() { String::new() } else { tr(desc) };
    Row { key, label: tr(label), desc, kind, enabled: true, waiting: false }
}

const PORT: Kind = Kind::Number { min: 1, max: 65535 };

impl Settings {
    /// the certificate file to read: the one chosen, or ("") the one in use
    pub fn cert_to_read(&self) -> &str {
        let files = self.value("web_ui_tls") == &json!(FILES);
        self.value("web_ui_cert_file").as_str().filter(|_| files).unwrap_or("")
    }

    pub(super) fn remote(&self) -> Vec<Section> {
        // (nothing to choose from before the core told it)
        if !self.core["values"]["web_ui"].is_boolean() {
            return Vec::new();
        }
        let on = |k: &str| self.value(k) == &json!(true);
        let saved = |k: &str| self.core["values"][k] == json!(true);
        let told = |k: &str| self.core["values"][k].as_str().unwrap_or("").to_string();
        let section = |title: &str, rows| Section { title: tr(title), rows };
        let address = |key, label: &str, which| {
            let url = told(key);
            (!url.is_empty()).then(|| Row { desc: url, ..row(key, label, "", Kind::Address(which)) })
        };

        let mut dash = vec![row(
            "web_ui",
            "Web dashboard",
            "A page for a phone's browser: start, stop and edit cards, flip switches, pick group members and profiles, run tests and read the log. Anyone with the address can use it unless sign-in is on",
            Kind::Switch,
        )];
        let mut out = Vec::new();
        if on("web_ui") {
            dash.extend(address(
                "web_ui_url",
                "Dashboard address (keep it private: it controls RouteDock)",
                Address::Dashboard,
            ));
            let mut auto = row(
                "web_ui_port_auto",
                "Automatic",
                "Automatic: RouteDock picks a free port no card uses and keeps it while it stays free. Off: this port is kept for the dashboard, and a card on it is refused",
                Kind::Switch,
            );
            auto.label = format!("{}: {}", tr("Port"), auto.label);
            dash.push(auto);
            if !on("web_ui_port_auto") {
                dash.push(row("web_ui_port", "Port", "", PORT));
            }
            dash.push(row(
                "web_ui_host",
                "Dashboard listens on",
                "The address of this PC the dashboard takes connections on: 0.0.0.0 for phones and PCs on every network, 127.0.0.1 for this PC only, or one of this PC's addresses for that network only",
                Kind::Pick(vec![(tr("Every network"), "0.0.0.0"), (tr("This PC only"), "127.0.0.1")]),
            ));
            out.push(section("Web dashboard", dash));
            out.push(section("HTTPS", self.https()));

            let mut login = vec![row(
                "web_ui_login",
                "Sign-in",
                "The address alone is not enough: the page asks for the password or the key file. Without \"Remember this device\" a sign-in lasts until the tab closes",
                Kind::Switch,
            )];
            if on("web_ui_login") {
                let set = saved("web_ui_pass_set");
                login.push(row(
                    "web_ui_password",
                    "Password (at least 8 characters)",
                    if set { "Saved (type a new one to replace it)" } else { "" },
                    Kind::Secret { min: PASSWORD_MIN, clear: set.then_some("password") },
                ));
                login.push(row(
                    "web_ui_remember_days",
                    "Remember a device for (days)",
                    "\"Remember this device\" keeps one cookie for this long. 0: never remembered",
                    Kind::Number { min: 0, max: 365 },
                ));
                let set = saved("web_ui_key_set");
                let mut key = row(
                    "web_ui_key",
                    "Key file",
                    "A file you upload on the sign-in page instead of typing a password. A new one replaces the old",
                    Kind::KeyFile { set },
                );
                key.desc += &format!("\n{}", tr(if set { "A key file is set" } else { "None made yet" }));
                login.push(key);
                login.push(row(
                    "web_ui_sign_out",
                    "Sign out every device",
                    "Every browser signed in, remembered or not, must sign in again",
                    Kind::Do(Do::SignOutAll),
                ));
            }
            out.push(section("Sign-in", login));
        } else {
            out.push(section("Web dashboard", dash));
        }

        let mut sub = vec![row(
            "sub_serve",
            "Subscription for other devices",
            "Phones and other PCs on the network add one address as a subscription and get the running server cards they can reach (share links, or a Clash file with /clash at the end)",
            Kind::Switch,
        )];
        if on("sub_serve") {
            sub.extend(address(
                "sub_serve_url",
                "Subscription address (keep it private: it gives the passwords)",
                Address::Subscription,
            ));
            sub.push(row("sub_serve_port", "Port", "", PORT));
        }
        out.push(section("Subscription for other devices", sub));
        out
    }

    fn https(&self) -> Vec<Row> {
        let on = |k: &str| self.value(k) == &json!(true);
        let told = |k: &str| self.core["values"][k].as_str().unwrap_or("").to_string();
        let mut rows = vec![row(
            "web_ui_tls",
            "HTTPS",
            "Encrypts the dashboard. Self-signed works at once but browsers warn until you trust it; Let's Encrypt needs a domain that points at this PC. With HTTPS on, browsers that can use it are sent there; HTTP/3 is used with a certificate browsers trust",
            Kind::Choice(["Off", "Self-signed", "Certificate files", "Let's Encrypt"].map(tr).to_vec()),
        )];
        let tls = self.value("web_ui_tls").as_u64().unwrap_or(0);
        match tls {
            SELF_SIGNED => rows.extend([
                row(
                    "web_ui_cert_names",
                    "Names in the certificate",
                    "The addresses and names you open the dashboard with, separated by commas (empty: localhost, this PC's address and its name)",
                    Kind::Text,
                ),
                row("web_ui_cert_days", "Valid for (days)", "", Kind::Number { min: 1, max: 3650 }),
            ]),
            FILES => rows.extend([
                row("web_ui_cert_file", "Certificate file (PEM, with its chain)", "", Kind::File),
                row("web_ui_key_file", "Private key file (PEM)", "", Kind::File),
            ]),
            LETS_ENCRYPT => {
                rows.extend([
                    row(
                        "web_ui_acme_domain",
                        "Domain",
                        "The name that points at this PC (several: separated by commas; *.example.com needs the DNS check)",
                        Kind::Text,
                    ),
                    row("web_ui_acme_email", "E-mail for expiry notices (optional)", "", Kind::Text),
                    row(
                        "web_ui_acme_challenge",
                        "How Let's Encrypt checks the domain",
                        "HTTP: Let's Encrypt connects to port 80 of this PC (forward port 80 on the router). DNS: a TXT record in the domain's Cloudflare zone, no port to open",
                        Kind::Choice(["HTTP (port 80)", "DNS (Cloudflare)"].map(tr).to_vec()),
                    ),
                ]);
                if self.value("web_ui_acme_challenge") == &json!(1) {
                    let mut token = row(
                        "web_ui_acme_cf_token",
                        "Cloudflare API token",
                        "A token that may edit the zone's DNS (Zone.DNS: Edit). It is kept encrypted for this user account",
                        Kind::Secret { min: 0, clear: None },
                    );
                    if self.core["values"]["web_ui_acme_cf_set"] == json!(true) {
                        token.desc = format!("{} · {}", tr("Saved (type to replace)"), token.desc);
                    }
                    rows.push(token);
                }
                let mut get = row("web_ui_acme_get", "Get certificate now", "", Kind::Do(Do::GetCert));
                // (it asks for what the core has, not for what is typed here)
                get.enabled = !self.changed() && on("web_ui_acme_tos");
                get.desc = if self.changed() { tr("Apply the settings first") } else { told("web_ui_acme_status") };
                rows.extend([
                    row(
                        "web_ui_acme_tos",
                        "I agree to Let's Encrypt's terms",
                        "The Let's Encrypt Subscriber Agreement: letsencrypt.org/repository",
                        Kind::Switch,
                    ),
                    get,
                    row(
                        "web_ui_acme_staging",
                        "Test service",
                        "Let's Encrypt's staging service: for trying the setup; browsers do not trust its certificates",
                        Kind::Switch,
                    ),
                    row("web_ui_acme_auto_renew", "Renew automatically", "", Kind::Switch),
                ]);
                if on("web_ui_acme_auto_renew") {
                    let mut days = row(
                        "web_ui_acme_renew_days",
                        "Days",
                        "Renews when the certificate runs out within this many days",
                        Kind::Number { min: 1, max: 60 },
                    );
                    // ("Days" says too little by itself)
                    days.label = format!("{} ({})", tr("Renew automatically"), days.label);
                    rows.push(days);
                }
            }
            _ => {}
        }
        if tls != 0 {
            let mut cert = row("web_ui_cert", "Certificate in use", "", Kind::Do(Do::ReadCert));
            cert.desc = Some(self.cert_read.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| told("web_ui_cert"));
            rows.push(cert);
        }
        rows
    }

    /// "web_cert" (what "Read certificate" found), "web_acme" (what Let's Encrypt is doing).
    pub fn remote_event(&mut self, v: &Value) {
        match v["ev"].as_str().unwrap_or("") {
            "web_cert" => self.cert_read = v["text"].as_str().unwrap_or("").into(),
            "web_acme" if self.loaded() => self.core["values"]["web_ui_acme_status"] = v["text"].clone(),
            _ => {}
        }
    }

    /// Whether `key` is typed in only, and never sent back by the core.
    pub fn is_secret(key: &str) -> bool {
        SECRETS.contains(&key)
    }

    /// The save was sent: once the core has it, what was typed as a secret goes.
    pub fn saving(&mut self, yes: bool) {
        self.saving = yes;
    }
}

#[cfg(test)]
mod tests {
    use super::{super::Tab, *};

    fn core() -> Value {
        json!({"values": {"web_ui": true, "web_ui_tls": 0, "web_ui_login": true, "web_ui_port": 8892,
            "web_ui_port_auto": false, "web_ui_host": "0.0.0.0", "web_ui_url": "http://10.0.0.2:8892/x/",
            "web_ui_pass_set": false, "web_ui_acme_tos": true, "web_ui_acme_challenge": 0, "sub_serve": false}})
    }

    fn from_core() -> Settings {
        let mut s = Settings::default();
        s.read(&core());
        s
    }

    fn has(s: &Settings, key: &str) -> bool {
        s.row(Tab::Remote, key).is_some()
    }

    #[test]
    fn what_is_off_has_no_rows_under_it() {
        let mut s = from_core();
        assert!(has(&s, "web_ui_url") && has(&s, "web_ui_port") && has(&s, "web_ui_password"));
        assert!(!has(&s, "web_ui_cert") && !has(&s, "sub_serve_port"));
        s.set("web_ui", json!(false));
        assert!(!has(&s, "web_ui_tls") && !has(&s, "web_ui_login") && has(&s, "sub_serve"));
        assert!(Settings::default().sections(Tab::Remote).is_empty());
    }

    #[test]
    fn a_password_is_kept_until_the_core_has_it() {
        let mut s = from_core();
        let r = s.row(Tab::Remote, "web_ui_password").unwrap();
        assert!(!s.typed(&r, "short") && s.invalid() == Some((Tab::Remote, "web_ui_password")));
        assert!(s.save()["values"]["web_ui_password"].is_null());
        s.read(&core());
        assert!(s.invalid().is_some(), "half a password stays as it is");
        assert!(s.typed(&r, "") && !s.changed());
        assert!(s.typed(&r, "long enough") && s.changed());
        // (news that is not of this save, then a save that was refused)
        s.read(&core());
        assert!(s.changed());
        s.saving(true);
        s.saving(false);
        s.read(&core());
        assert_eq!(s.save()["values"]["web_ui_password"], "long enough");
        s.saving(true);
        s.read(&core());
        assert!(!s.changed() && s.save()["values"]["web_ui_password"].is_null());
        assert_eq!(s.text("web_ui_password").as_deref(), Some(""), "its box is emptied");
    }

    #[test]
    fn a_certificate_is_asked_for_with_what_is_saved() {
        let mut s = from_core();
        s.set("web_ui_tls", json!(LETS_ENCRYPT));
        assert!(!s.row(Tab::Remote, "web_ui_acme_get").unwrap().enabled);
        s.core["values"]["web_ui_tls"] = json!(LETS_ENCRYPT);
        s.revert();
        s.remote_event(&json!({"ev": "web_acme", "text": "starting"}));
        let get = s.row(Tab::Remote, "web_ui_acme_get").unwrap();
        assert!(get.enabled && get.desc == "starting");
        assert!(!has(&s, "web_ui_acme_cf_token"));
        s.set("web_ui_acme_challenge", json!(1));
        assert!(has(&s, "web_ui_acme_cf_token"));
    }

    #[test]
    fn only_a_chosen_file_is_read() {
        let mut s = from_core();
        s.set("web_ui_cert_file", json!("C:/a.pem"));
        assert_eq!(s.cert_to_read(), "");
        s.set("web_ui_tls", json!(FILES));
        assert_eq!(s.cert_to_read(), "C:/a.pem");
        s.remote_event(&json!({"ev": "web_cert", "text": "a.com"}));
        assert_eq!(s.row(Tab::Remote, "web_ui_cert").unwrap().desc, "a.com");
        // (the settings came again: it may be another one)
        s.read(&core());
        assert!(s.cert_read.is_empty());
    }
}
