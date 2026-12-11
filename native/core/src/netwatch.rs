//! Switching by network: which network this PC is on (its Wi-Fi name, else Windows' name for the connection, and
//! its LAN address) and the rules the user wrote, one a line:
//!
//! ```text
//! HomeWiFi = Home                  a Wi-Fi (or network) name -> a profile
//! 10.20.0.0/16 = Work              the LAN address in a range -> a profile
//! Cafe = switch Kill on            -> an IF switch on / off
//! * = Travel                       any other network
//! ```
//!
//! Lines starting with '#' are comments. Every matching line acts (at most one profile: the first); the '*' lines
//! act only when no other line matched.

use crate::i18n::tr;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct NetNow {
    /// the Wi-Fi name, else the network's name as the system shows it ("" = none known)
    pub name: String,
    /// this PC's LAN address ("" = none)
    pub ip: String,
}

impl NetNow {
    /// "HomeWiFi (192.168.0.23)" for the settings page and the log
    pub fn label(&self) -> String {
        match (self.name.is_empty(), self.ip.is_empty()) {
            (false, false) => format!("{} ({})", self.name, self.ip),
            (false, true) => self.name.clone(),
            (true, false) => self.ip.clone(),
            (true, true) => tr("no network"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum When {
    Name(String),
    Range(String),
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Profile(String),
    Switch(String, bool),
}

/// The rules in `text`, and an error for each line that is not one
pub fn parse(text: &str) -> (Vec<(When, Action)>, Vec<String>) {
    let (mut rules, mut errs) = (vec![], vec![]);
    for (n, raw) in text.lines().enumerate() {
        let l = raw.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let bad = |why: &str| tr("Line {n}: {why}").replace("{n}", &(n + 1).to_string()).replace("{why}", why);
        let Some((w, a)) = l.split_once('=') else {
            errs.push(bad(&tr("write it as \"network = profile\"")));
            continue;
        };
        let (w, a) = (w.trim().trim_matches('"'), a.trim());
        if w.is_empty() || a.is_empty() {
            errs.push(bad(&tr("write it as \"network = profile\"")));
            continue;
        }
        let when = if w == "*" {
            When::Other
        } else if crate::ruletest::parse_cidr(w).is_some() {
            When::Range(w.to_string())
        } else {
            When::Name(w.to_string())
        };
        let words: Vec<&str> = a.split_whitespace().collect();
        let action = match words.as_slice() {
            ["switch", name @ .., state] if !name.is_empty() => match state.to_ascii_lowercase().as_str() {
                "on" => Action::Switch(name.join(" "), true),
                "off" => Action::Switch(name.join(" "), false),
                _ => {
                    errs.push(bad(&tr("a switch is turned \"on\" or \"off\"")));
                    continue;
                }
            },
            _ => Action::Profile(a.trim_matches('"').to_string()),
        };
        rules.push((when, action));
    }
    (rules, errs)
}

/// One routine on the Routines page: when (a network name, an address range or any other network), what it
/// does (in order), and whether it is on. Stored as rule lines: one line per action, a routine that is off with
/// each line after "#off ".
#[derive(Clone, Debug, PartialEq)]
pub struct Routine {
    pub on: bool,
    pub when: When,
    pub actions: Vec<Action>,
}

const OFF: &str = "#off ";

fn when_text(w: &When) -> String {
    match w {
        When::Name(n) => n.clone(),
        When::Range(r) => r.clone(),
        When::Other => "*".into(),
    }
}

fn action_text(a: &Action) -> String {
    match a {
        Action::Profile(p) => p.clone(),
        Action::Switch(n, on) => format!("switch {n} {}", if *on { "on" } else { "off" }),
    }
}

/// The routines in the rule text: lines next to each other with the same network (and on / off) are one
/// routine. Lines that are not rules (and comments) are left out; what `routines_text` writes back.
pub fn routines(text: &str) -> Vec<Routine> {
    let mut out: Vec<Routine> = vec![];
    for raw in text.lines() {
        let l = raw.trim();
        let (on, rule) = match l.strip_prefix(OFF.trim_end()) {
            Some(rest) => (false, rest.trim()),
            None if l.starts_with('#') => continue,
            None => (true, l),
        };
        let (rules, _) = parse(rule);
        let Some((when, action)) = rules.into_iter().next() else { continue };
        match out.last_mut() {
            Some(r) if r.on == on && r.when == when => r.actions.push(action),
            _ => out.push(Routine { on, when, actions: vec![action] }),
        }
    }
    out
}

/// The rule text for `routines` (a routine without actions writes nothing; an empty network is skipped)
pub fn routines_text(routines: &[Routine]) -> String {
    let mut lines = vec![];
    for r in routines {
        let w = when_text(&r.when);
        if w.trim().is_empty() {
            continue;
        }
        for a in &r.actions {
            let a = action_text(a);
            if a.trim().is_empty() || a.trim() == "switch  on" || a.trim() == "switch  off" {
                continue;
            }
            lines.push(format!("{}{w} = {a}", if r.on { "" } else { OFF }));
        }
    }
    lines.join("\n")
}

/// What the rules do on network `now`
pub fn actions(rules: &[(When, Action)], now: &NetNow) -> Vec<Action> {
    let hit = |w: &When| match w {
        When::Name(n) => !now.name.is_empty() && n.eq_ignore_ascii_case(&now.name),
        When::Range(r) => now.ip.parse().ok().is_some_and(|ip| crate::ruletest::in_cidr(ip, r)),
        When::Other => false,
    };
    let mut out: Vec<Action> = rules.iter().filter(|(w, _)| hit(w)).map(|(_, a)| a.clone()).collect();
    if out.is_empty() {
        out = rules.iter().filter(|(w, _)| *w == When::Other).map(|(_, a)| a.clone()).collect();
    }
    // (one profile: the first)
    let mut seen_profile = false;
    out.retain(|a| match a {
        Action::Profile(_) => !std::mem::replace(&mut seen_profile, true),
        _ => true,
    });
    out
}

/// The network now (runs small system tools: call it off the UI thread)
pub fn current() -> NetNow {
    let ip = crate::wg::local_lan_ip();
    let ip = if ip.starts_with("127.") { String::new() } else { ip };
    NetNow { name: imp::wifi_name().or_else(imp::network_name).unwrap_or_default(), ip }
}

/// the value of the first line "key : value" (key trimmed, exactly `key`)
#[cfg(any(windows, test))]
fn field(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k.trim() == key).then(|| v.trim().to_string()).filter(|v| !v.is_empty())
    })
}

fn output(cmd: &str, args: &[&str]) -> Option<String> {
    let mut c = std::process::Command::new(cmd);
    c.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let out = c.output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(windows)]
mod imp {
    pub fn wifi_name() -> Option<String> {
        // (the "SSID" line, not "BSSID"; the labels are not translated)
        super::field(&super::output("netsh", &["wlan", "show", "interfaces"])?, "SSID")
    }
    /// Windows' name for the connected network (the Wi-Fi name, or "Network 2" for a cable)
    pub fn network_name() -> Option<String> {
        let ps = "(Get-NetConnectionProfile | Where-Object { $_.IPv4Connectivity -eq 'Internet' } | Select-Object -First 1).Name";
        let out = super::output("powershell", &["-NoProfile", "-NonInteractive", "-Command", ps])?;
        Some(out.trim().to_string()).filter(|s| !s.is_empty())
    }
}

#[cfg(target_os = "macos")]
mod imp {
    pub fn wifi_name() -> Option<String> {
        let out = super::output("networksetup", &["-getairportnetwork", "en0"])?;
        out.split_once(':').map(|(_, n)| n.trim().to_string()).filter(|n| !n.is_empty())
    }
    pub fn network_name() -> Option<String> {
        None
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    pub fn wifi_name() -> Option<String> {
        let out = super::output("nmcli", &["-t", "-f", "active,ssid", "dev", "wifi"])?;
        out.lines().find_map(|l| l.strip_prefix("yes:").map(String::from)).filter(|n| !n.is_empty())
    }
    pub fn network_name() -> Option<String> {
        let out = super::output("nmcli", &["-t", "-f", "NAME", "connection", "show", "--active"])?;
        out.lines().map(str::trim).find(|n| !n.is_empty() && *n != "lo").map(String::from)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn routines_read_and_write_back() {
        let text = "HomeWiFi = Home\nHomeWiFi = switch Kill off\n# a note\n10.20.0.0/16 = Work\n#off Cafe = switch Kill on\n* = Travel";
        let r = routines(text);
        assert_eq!(r.len(), 4, "{r:?}");
        assert_eq!(r[0].when, When::Name("HomeWiFi".into()));
        assert_eq!(r[0].actions, vec![Action::Profile("Home".into()), Action::Switch("Kill".into(), false)]);
        assert_eq!(r[1].when, When::Range("10.20.0.0/16".into()));
        assert!(!r[2].on && r[2].actions == vec![Action::Switch("Kill".into(), true)]);
        assert_eq!(r[3].when, When::Other);
        let back = routines_text(&r);
        assert_eq!(
            back,
            "HomeWiFi = Home\nHomeWiFi = switch Kill off\n10.20.0.0/16 = Work\n#off Cafe = switch Kill on\n* = Travel"
        );
        // a routine that is off does nothing; the text still parses as rules
        let (rules, errs) = parse(&back);
        assert!(errs.is_empty() && rules.len() == 4, "{errs:?}");
        // half-made routines (no network, no target) write nothing
        let half = vec![
            Routine { on: true, when: When::Name(String::new()), actions: vec![Action::Profile("A".into())] },
            Routine { on: true, when: When::Name("X".into()), actions: vec![Action::Profile(String::new())] },
        ];
        assert_eq!(routines_text(&half), "");
    }

    use super::*;

    #[test]
    fn rules_and_actions() {
        let text = "# mine\nHomeWiFi = Home\n10.20.0.0/16 = Work\nCafe = switch Kill on\n\"My Net\" = switch Ads off\n* = Travel\nbad line\nX = switch Y maybe\n";
        let (rules, errs) = parse(text);
        assert_eq!(rules.len(), 5);
        assert_eq!(errs.len(), 2, "{errs:?}");
        assert!(errs[0].contains('7') && errs[1].contains('8'));
        let at = |name: &str, ip: &str| actions(&rules, &NetNow { name: name.into(), ip: ip.into() });
        assert_eq!(at("homewifi", "192.168.0.2"), [Action::Profile("Home".into())]);
        assert_eq!(at("Office", "10.20.3.4"), [Action::Profile("Work".into())]);
        assert_eq!(at("Cafe", "172.16.0.9"), [Action::Switch("Kill".into(), true)]);
        assert_eq!(at("My Net", ""), [Action::Switch("Ads".into(), false)]);
        assert_eq!(at("Airport", "100.64.0.1"), [Action::Profile("Travel".into())]);
        // a name and a range both: one profile, the first
        assert_eq!(at("HomeWiFi", "10.20.0.1"), [Action::Profile("Home".into())]);
        assert_eq!(
            field("    BSSID : aa\n    SSID                   : Home Net\n", "SSID").as_deref(),
            Some("Home Net")
        );
        assert_eq!(NetNow { name: "A".into(), ip: "1.2.3.4".into() }.label(), "A (1.2.3.4)");
    }
}
