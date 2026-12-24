//! Windows Firewall rules that shut other devices out (`proxydock_core::firewall`): looked for while something is
//! open to them, said on the card, in the log and in the settings, and taken away when the user allows it.

use super::*;
use proxydock_core::firewall::{self, Shut};

/// how often the rules are read: Windows adds one when its prompt is answered, which it does not tell
const LOOK_EVERY: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct Firewall {
    /// what other devices cannot reach now
    shut: Vec<Shut>,
    looking: bool,
    /// the rules are being changed (the UAC prompt is up)
    changing: bool,
    next: Option<Instant>,
}

impl Controller {
    pub(super) fn firewall_tick(&mut self) {
        let now = Instant::now();
        if !cfg!(windows) || self.fw.looking || self.fw.next.is_some_and(|t| now < t) {
            return;
        }
        self.fw.next = Some(now + LOOK_EVERY);
        self.fw.looking = true;
        let (cards, glob, tx) = (self.proxies.clone(), self.glob.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let shut = look(&cards, &glob);
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                c.fw.looking = false;
                c.firewall_found(shut);
            })));
        });
    }

    fn firewall_found(&mut self, shut: Vec<Shut>) {
        if shut == self.fw.shut {
            return;
        }
        let old = std::mem::replace(&mut self.fw.shut, shut);
        for s in self.fw.shut.clone().iter().filter(|s| !old.iter().any(|o| o.id == s.id)) {
            let msg = tr("{text}. Allow them in Settings > System and startup").replace("{text}", &s.text());
            match self.proxy(&s.id).cloned() {
                Some(p) => self.card_log(&p, Level::Warn, &msg),
                None if s.id.is_empty() => {
                    self.app_log(Level::Warn, &format!("{}: {msg}", tr("Web dashboard and subscription")))
                }
                // (deleted meanwhile)
                None => {}
            }
        }
        self.send_canvas();
        self.send_settings();
    }

    /// a shut card's block: the line that says so, and the way out in its menu
    pub(super) fn firewall_on_block(&self, id: &str, node: &mut Value) {
        let Some(s) = self.fw.shut.iter().find(|s| s.id == id && !id.is_empty()) else { return };
        if let Some(lines) = node["lines"].as_array_mut() {
            lines.push(json!([s.text(), 1]));
        }
        if let Some(head) = node["menu"]["head"].as_array_mut() {
            head.push(json!({"action": "firewall.allow", "title": tr("Allow in Windows Firewall")}));
        }
    }

    /// for the settings: what is shut and whether the rules are being changed; null when nothing is
    pub(super) fn firewall_json(&self) -> Value {
        let mut names: Vec<String> = vec![];
        for s in &self.fw.shut {
            let name = match self.proxy(&s.id) {
                Some(p) => name_of(p),
                None if s.id.is_empty() => tr("Web dashboard and subscription"),
                None => continue,
            };
            if !names.contains(&name) {
                names.push(name);
            }
        }
        if names.is_empty() {
            return Value::Null;
        }
        json!({"names": names.join(", "), "busy": self.fw.changing})
    }

    /// Lets the programs of what is shut in (one card's, or all of them), in the background: Windows asks for
    /// administrator rights.
    pub(super) fn firewall_allow(&mut self, id: Option<&str>) {
        let mut programs: Vec<PathBuf> = vec![];
        for s in self.fw.shut.iter().filter(|s| id.is_none_or(|id| s.id == id)) {
            if !programs.contains(&s.program) {
                programs.push(s.program.clone());
            }
        }
        if programs.is_empty() || std::mem::replace(&mut self.fw.changing, true) {
            return;
        }
        self.send_settings();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = firewall::allow(&programs);
            let _ = tx.send(Msg::Work(Box::new(move |c: &mut Controller| {
                c.fw.changing = false;
                c.fw.next = None;
                match r {
                    Ok(msg) => {
                        c.app_log(Level::Setting, &tr("Firewall: {msg}").replace("{msg}", &msg));
                        c.broadcast(&json!({"ev": "info", "message": msg}));
                    }
                    Err(e) => {
                        let msg = format!("{}: {e}", tr("Firewall change failed"));
                        c.broadcast(&json!({"ev": "error", "message": msg}));
                    }
                }
                c.send_settings();
            })));
        });
    }
}

fn look(cards: &[Value], glob: &Map<String, Value>) -> Vec<Shut> {
    use proxydock_core::singbox;
    let open =
        |on: &str, host: &str| glob[on] == json!(true) && !singbox::is_loopback_host(glob[host].as_str().unwrap_or(""));
    // (the app's own servers: they answer from this program)
    let servers: Vec<u16> =
        [("web_ui", "web_ui_host", "web_ui_port"), ("sub_serve", "sub_serve_host", "sub_serve_port")]
            .into_iter()
            .filter(|(on, host, _)| open(on, host))
            .filter_map(|(_, _, port)| glob[port].as_u64().and_then(|p| u16::try_from(p).ok()))
            .collect();
    let others = |p: &Value| {
        p["inbound"]["type"] != "tun" && !singbox::is_loopback_host(p["inbound"]["host"].as_str().unwrap_or(""))
    };
    if servers.is_empty() && !cards.iter().any(others) {
        return vec![];
    }
    let st = firewall::read();
    let (sing_box, hysteria) = (singbox::find_binary(glob), singbox::find_hysteria(glob));
    let mut out = firewall::shut_cards(&st, cards, sing_box.as_deref(), hysteria.as_deref());
    if let Ok(exe) = std::env::current_exe() {
        out.extend(servers.iter().find_map(|port| firewall::shut_server(&st, &exe, *port)));
    }
    out
}
